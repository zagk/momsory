//! momsory native GPUI prototype.
//!
//! Reuses the existing Rust core (`app-core`, `audio-core`, `skin-core`) and
//! draws the window with GPUI Kit (no WebView2, no Svelte). The first milestone
//! proves the foundation: window, library sidebar with search input, playback
//! controls, seek/volume sliders, live spectrum, cover thumbnails, and a
//! Glint-style theme / plugin market surface.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use app_core::{
    AppCore, AppearanceScope, AppearanceSettings, LAYOUT_VERSION, LayoutConfig, LayoutDirection,
    LayoutNode, LayoutSize, LibraryView, PanelId, PlaybackStatus, PlayerState, PlaylistView,
    PluginInfo, RepeatMode, ReplayGainMode, SortKey, Track, read_cover_thumb_bytes,
};
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::file_dialog;
use crate::font_bundles::{self, FontBundleRegistry};
use crate::palette::{
    MISSING_FONT_PROBE, MIX_SLOT_KEYS, MixOverrides, MixPartMode, MixParts, Palette,
    apply_to_gpui_kit, color as c, import_theme_json, is_builtin_theme, load_themes,
    mix_palettes_custom, mix_slot_get, relative_luminance, resolve_palette_fonts, theme_to_json,
};
use crate::remote_plugins::{self, RemotePluginEntry};
use crate::remote_themes::{self, RemoteThemeEntry, RemoteThemePreview, ThemeIndex};
use crate::scan::{ScanEvent, ScanHandle};
use crate::single_instance::{self, SingleInstanceGuard};
use crate::skin_render::{
    LoadedSkin, eval_bool_binding, eval_text_binding, knob_circle_polygon, knob_line_quad,
    knob_ring_polygon, lerp_color, load_skin, parse_css_color, parse_font, resolve_color,
    text_align_of,
};
use crate::smtc::{self, SmtcAction, SmtcBridge, SmtcUpdate};
use crate::tray::{TrayAction, TrayClient, TrayHandle};
use crate::updater::{self, UpdateInfo};
use crate::visualizer::{
    DESIGN_HEIGHT, DESIGN_WIDTH, VisualizerCommand, VisualizerFrame, VisualizerWorker,
    WORKER_FRAME_TIMEOUT, paint_visualizer,
};
use crate::vu_analog;
use crate::watcher::FolderWatcher;
use skin_core::{
    Anchor, AnchorEdge, ButtonElement, ContainerElement, CoverPlaceholder, Element, ImageElement,
    MeterChannels, MeterOrientation, Skin as SkinModel, TextElement, TextStyle,
};

const TICK_MS: u64 = 33;

/// File-type filters for the native filtered dialogs (`file_dialog`): the
/// theme JSON import/export, Skin Maker image pickers and M3U open/save
/// commands pre-filter their extensions instead of using GPUI's unfiltered
/// `prompt_for_paths` / `prompt_for_new_path`.
const THEME_JSON_FILTERS: &[file_dialog::FileFilter] = &[file_dialog::FileFilter {
    label: "Momsory / JSON 테마 (*.json)",
    patterns: &["*.json"],
}];
const SKIN_IMAGE_FILTERS: &[file_dialog::FileFilter] = &[
    file_dialog::FileFilter {
        label: "이미지 (*.svg;*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp)",
        patterns: &[
            "*.svg", "*.png", "*.jpg", "*.jpeg", "*.webp", "*.gif", "*.bmp",
        ],
    },
    file_dialog::FileFilter {
        label: "SVG 벡터 (*.svg)",
        patterns: &["*.svg"],
    },
    file_dialog::FileFilter {
        label: "PNG 이미지 (*.png)",
        patterns: &["*.png"],
    },
    file_dialog::FileFilter {
        label: "JPEG 이미지 (*.jpg;*.jpeg)",
        patterns: &["*.jpg", "*.jpeg"],
    },
    file_dialog::FileFilter {
        label: "WebP 이미지 (*.webp)",
        patterns: &["*.webp"],
    },
    file_dialog::FileFilter {
        label: "GIF 이미지 (*.gif)",
        patterns: &["*.gif"],
    },
    file_dialog::FileFilter {
        label: "BMP 이미지 (*.bmp)",
        patterns: &["*.bmp"],
    },
];
const M3U_FILTERS: &[file_dialog::FileFilter] = &[file_dialog::FileFilter {
    label: "M3U 재생목록 (*.m3u;*.m3u8)",
    patterns: &["*.m3u", "*.m3u8"],
}];

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PrototypeState {
    active_theme: String,
    /// Library grid view shows individual track tiles instead of folder tiles.
    library_grid_tracks: bool,
    /// Last windowed geometry + maximized flag, restored on launch.
    window: Option<SavedWindowBounds>,
}

/// Window geometry persisted to `gpui-state.json` (`window: { x, y, width,
/// height, maximized }`); `x`/`y`/`width`/`height` are the restore (windowed)
/// bounds in logical pixels even while maximized.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedWindowBounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

const MIN_WINDOW_WIDTH: f32 = 940.0;
const MIN_WINDOW_HEIGHT: f32 = 620.0;
/// Quiet time after the last window move/resize before geometry is persisted.
const WINDOW_SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

/// Target pane of an OS file drag (`ExternalPaths`) hovering the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropPane {
    Library,
    Playlist,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarketView {
    Player,
    Themes,
    Plugins,
    Editor,
}

struct SkinEditorState {
    draft: SkinModel,
    selected_id: Option<String>,
    multi_selected: BTreeSet<String>,
    selected_color: Option<String>,
    selected_resource: Option<String>,
    selected_slot: Option<String>,
    assets: BTreeMap<String, String>,
    preview_skin: LoadedSkin,
    zoom: f32,
    pan: [f32; 2],
    undo: Vec<SkinModel>,
    redo: Vec<SkinModel>,
    input_session: EditorInputSession,
    error: Option<String>,
}

/// Coalesces consecutive keystrokes in one Skin Maker inspector input into a
/// single undo step: the first change of a typing session pushes an undo
/// snapshot, later changes in the same field do not until the session ends
/// (blur, Enter, selection change, any other undoable edit, undo/redo).
#[derive(Default)]
struct EditorInputSession {
    field: Option<&'static str>,
}

impl EditorInputSession {
    /// Records an edit in `field` and returns `true` when it starts a new
    /// typing session (i.e. an undo snapshot should be pushed now).
    fn begin(&mut self, field: &'static str) -> bool {
        let starts = self.field != Some(field);
        self.field = Some(field);
        starts
    }

    /// Ends the current typing session (the next edit pushes a new snapshot).
    fn end(&mut self) {
        self.field = None;
    }

    /// Ends the session only when it belongs to `field` (blur / Enter).
    fn end_field(&mut self, field: &'static str) {
        if self.field == Some(field) {
            self.field = None;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorDragMode {
    Move,
    Resize,
}

#[derive(Clone)]
struct EditorCanvasDrag {
    id: String,
    mode: EditorDragMode,
    start_x: f32,
    start_y: f32,
    start_rect: [f32; 4],
    parent_size: [f32; 2],
    zoom: f32,
    /// Other selected elements moved together with `id` during a Move drag
    /// (`(id, start_rect, parent_size)`; empty for Resize or single selection).
    others: Vec<(String, [f32; 4], [f32; 2])>,
    /// Container children captured at drag start (Resize mode only) so anchor
    /// re-flow always starts from a clean base without cumulative drift.
    children_snapshot: Option<Vec<Element>>,
}

#[derive(Clone)]
struct EditorPanDrag {
    start_x: f32,
    start_y: f32,
    start_pan: [f32; 2],
}

#[derive(Clone)]
struct KnobKeyboardState {
    id: String,
    /// Knob rect in rendered skin pixels `[x, y, w, h]` (for the tooltip).
    rect: [f32; 4],
    bind: String,
    max_bind: Option<String>,
    action: String,
}

struct VisualizerRuntime {
    id: String,
    worker: VisualizerWorker,
    commands: Vec<VisualizerCommand>,
    started: Instant,
    design_size: [f32; 2],
    /// When the currently in-flight frame was sent to the worker thread.
    frame_sent_at: Option<Instant>,
    /// Last host→worker `state` message sent (JSON key), so metadata/playback
    /// messages go out only when they change.
    last_host_message: Option<String>,
}

/// Remote theme / plugin cards shown per "더 보기" page (3 columns × 3 rows
/// at the default window width).
const REMOTE_PAGE_SIZE: usize = 9;

struct RemoteGalleryState {
    index_url: String,
    entries: Vec<RemoteThemeEntry>,
    /// Search text: every whitespace-separated term must appear (case
    /// insensitive) in the entry's id, name, author, tags or about.
    query: String,
    /// Selected mode chip (`None` = 전체, otherwise `dark`/`light`/`system`).
    mode: Option<&'static str>,
    /// Client-side sort order of the filtered cards (기본/이름/작성자).
    sort: RemoteSort,
    /// Number of filtered cards currently shown ("더 보기" adds a page).
    visible: usize,
    loaded: bool,
    from_cache: bool,
    loading: bool,
    installing: Option<String>,
    /// Cancel flag of the in-flight index fetch or theme download (set by the
    /// `취소` buttons; checked between WinHTTP reads).
    cancel: Option<Arc<AtomicBool>>,
    status: Option<String>,
    error: Option<String>,
}

/// A downloaded and minisign-verified installer waiting for the user to
/// start it (`/P /UPDATE`, then the app exits).
struct StagedUpdate {
    version: String,
    path: PathBuf,
    bytes: u64,
}

struct PluginGalleryState {
    index_url: String,
    entries: Vec<RemotePluginEntry>,
    /// Key ids revoked by the loaded index (`revokedKeys`), merged with the
    /// environment revocations when a package is verified.
    revoked_keys: Vec<String>,
    /// Publisher key delegations carried by the loaded index (`delegations`).
    delegations: Vec<remote_plugins::PublisherDelegation>,
    /// Search text: every whitespace-separated term must appear (case
    /// insensitive) in the entry's id, name, author, kind, about or
    /// permissions.
    query: String,
    /// Selected kind chip (`None` = 전체, otherwise a `PLUGIN_KINDS` entry).
    kind: Option<&'static str>,
    /// Client-side sort order of the filtered cards (기본/이름/작성자).
    sort: RemoteSort,
    /// Number of filtered cards currently shown ("더 보기" adds a page).
    visible: usize,
    loaded: bool,
    from_cache: bool,
    loading: bool,
    installing: Option<String>,
    /// Cancel flag of the in-flight index fetch or package download.
    cancel: Option<Arc<AtomicBool>>,
    status: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
struct UpdateState {
    loading: bool,
    checked: bool,
    info: Option<UpdateInfo>,
    error: Option<String>,
    /// Download + minisign verification running on the background executor.
    verifying: bool,
    /// Latest `(downloaded, total)` mirrored from the background task.
    progress: Option<(u64, Option<u64>)>,
    progress_shared: Arc<std::sync::Mutex<Option<(u64, Option<u64>)>>>,
    staged: Option<StagedUpdate>,
    install_error: Option<String>,
}

/// Shared Win32 window-shell state: the main HWND plus the close-to-tray /
/// tray-availability / explicit-quit flags read by the `on_window_should_close`
/// callback (which only gets `&mut Window, &mut App`, not the entity).
struct UiShellFlags {
    hwnd: AtomicIsize,
    close_to_tray: AtomicBool,
    tray_active: AtomicBool,
    quitting: AtomicBool,
    /// Client for tooltip/balloon updates; `None` while no tray icon exists.
    tray_client: std::sync::Mutex<Option<TrayClient>>,
    /// The "still running in the tray" balloon is shown only once per run.
    hide_balloon_shown: AtomicBool,
}

const TRACK_COLOR_PRESETS: &[(&str, &str)] = &[
    ("빨강", "#7a2b3a"),
    ("주황", "#7a4e1e"),
    ("노랑", "#6b6420"),
    ("초록", "#245f43"),
    ("청록", "#1f5866"),
    ("파랑", "#274c8a"),
    ("보라", "#523a86"),
    ("분홍", "#7a3563"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrackMenuSource {
    Library,
    Queue,
}

#[derive(Clone)]
struct TrackMenuState {
    track_id: String,
    title: String,
    path: String,
    source: TrackMenuSource,
    queue_index: Option<usize>,
    x: f32,
    y: f32,
    error: Option<String>,
}

#[derive(Clone)]
enum PendingDelete {
    QueueTrack { index: usize, title: String },
    QueueFolder { key: String, label: String },
}

#[derive(Clone)]
struct KnobDragState {
    id: String,
    rect: [f32; 4],
    start_y: f32,
    start_value: f32,
    value: f32,
    max_value: f32,
    is_seek: bool,
    action: String,
}

/// Per-element clock of a running `Animator` strip (web `SkinAnimator`
/// parity): each strip starts when it becomes active (`playWhen` true or
/// absent), restarts when its `fps` / `frames` / `loop` change or after
/// `playWhen` turns false and true again, and otherwise keeps its own phase
/// independent of playback and of other strips.
#[derive(Clone, Copy)]
struct AnimatorClock {
    started: Instant,
    fps: f32,
    frames: u32,
    loop_animation: bool,
    frame: u32,
}

impl AnimatorClock {
    fn new(now: Instant, fps: f32, frames: u32, loop_animation: bool) -> Self {
        Self {
            started: now,
            fps,
            frames: frames.max(2),
            loop_animation,
            frame: 0,
        }
    }

    fn matches(&self, fps: f32, frames: u32, loop_animation: bool) -> bool {
        (self.fps - fps).abs() < f32::EPSILON
            && self.frames == frames
            && self.loop_animation == loop_animation
    }

    /// Frame at `now`: `floor(elapsed * fps)`, wrapped for looping strips and
    /// clamped to the last frame (stopping there) for one-shot strips.
    fn frame_at(&self, now: Instant) -> u32 {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let raw = (elapsed * self.fps).floor().max(0.0) as u32;
        if self.loop_animation {
            raw % self.frames
        } else {
            raw.min(self.frames - 1)
        }
    }
}

/// Static description of one `Animator` element for [`MomsoryApp::update_animator_clocks`].
struct AnimatorSpec {
    id: String,
    frames: u32,
    fps: f32,
    loop_animation: bool,
    running: bool,
}

/// Collects every `Animator` in `elements` (recursing into containers) with
/// the web runtime's clamps: frames 2–64, fps 1–60 (default 12), loop default
/// true, `playWhen` evaluated against the current player/UI state.
fn collect_animator_specs(
    elements: &[Element],
    state: &PlayerState,
    library_hidden: bool,
    playlist_hidden: bool,
    eq_open: bool,
    out: &mut Vec<AnimatorSpec>,
) {
    for element in elements {
        if let Element::Animator(item) = element {
            let frames = item.frames.clamp(2, 64);
            let fps = item
                .fps
                .filter(|fps| fps.is_finite())
                .unwrap_or(12.0)
                .clamp(1.0, 60.0);
            let loop_animation = item.loop_animation.unwrap_or(true);
            let running = item
                .play_when
                .as_deref()
                .map(|binding| {
                    eval_bool_binding(binding, state, library_hidden, playlist_hidden, eq_open)
                })
                .unwrap_or(true);
            out.push(AnimatorSpec {
                id: item.id.clone(),
                frames,
                fps,
                loop_animation,
                running,
            });
        }
        if let Some(children) = element.children() {
            collect_animator_specs(
                children,
                state,
                library_hidden,
                playlist_hidden,
                eq_open,
                out,
            );
        }
    }
}

/// Floating value bubble for a skin Knob. Shown while dragging and for a
/// short time after a drag ends (220 ms), a wheel notch (900 ms) or an
/// arrow-key nudge (850 ms), matching the web `SkinKnob` tooltip timing.
#[derive(Clone)]
struct KnobTooltip {
    id: String,
    text: String,
    /// Knob rect in the rendered skin's pixels `[x, y, w, h]`.
    rect: [f32; 4],
    /// Auto-hide deadline; `None` while a drag is in progress.
    hide_at: Option<Instant>,
}

/// In-progress library sidebar splitter drag (preview width until release).
#[derive(Clone, Copy)]
struct SidebarResize {
    start_x: f32,
    start_width: f32,
    width: f32,
    /// +1 when the splitter is on the sidebar's right edge (library on the
    /// left), -1 when the sidebar is on the right and the splitter is on its
    /// left edge.
    sign: f32,
}

/// Right-click AIMP VU skin picker anchored at the click position.
struct VuMenuState {
    x: f32,
    y: f32,
}

#[derive(Clone)]
struct QueueTrackDrag {
    index: usize,
    folder_key: String,
    label: String,
}

#[derive(Clone)]
struct QueueFolderDrag {
    key: String,
    label: String,
}

#[derive(Clone)]
struct LibraryDrag {
    paths: Vec<String>,
    label: String,
}

#[derive(Clone)]
struct LibraryFolderDrag {
    key: String,
    label: String,
}

#[derive(Clone)]
struct LibraryTrackReorderDrag {
    path: String,
    folder_key: String,
    label: String,
}

struct DragPreview {
    label: SharedString,
    bg: Hsla,
    accent: Hsla,
    text: Hsla,
}

impl DragPreview {
    fn new(label: impl Into<SharedString>, bg: Hsla, accent: Hsla, text: Hsla) -> Self {
        Self {
            label: label.into(),
            bg,
            accent,
            text,
        }
    }
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px(px(10.))
            .py(px(5.))
            .gap(px(6.))
            .items_center()
            .rounded(px(8.))
            .bg(self.bg.opacity(0.96))
            .border_1()
            .border_color(self.accent)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.text)
            .child(
                Icon::new(IconName::GripVertical)
                    .size(px(12.))
                    .text_color(self.accent),
            )
            .child(self.label.clone())
    }
}

pub struct MomsoryApp {
    core: AppCore,
    state: PlayerState,
    /// Filesystem watcher for library sources (`watchFolders`): the worker
    /// thread reports debounced batches; the tick applies them to `core` on
    /// the UI thread.
    watcher: FolderWatcher,
    /// Source list last synced to the watcher (`None` before the startup sync).
    watch_synced: Option<Vec<String>>,
    /// Last observed window geometry (from `Window::window_bounds`), the last
    /// persisted geometry, and the debounce deadline for saving changes.
    window_bounds_observed: Option<SavedWindowBounds>,
    window_bounds_saved: Option<SavedWindowBounds>,
    window_bounds_save_at: Option<Instant>,
    /// Background initial/add scan thread currently running (progress events
    /// update `AppCore::set_scan_progress`, the final event applies the result).
    scan_job: Option<ScanHandle>,
    /// Notice label for the running add scan (`음악 폴더 추가` / `라이브러리에
    /// 추가` / `재생목록에 추가`).
    scan_add_label: &'static str,
    /// OS file drag (`ExternalPaths`) hover state: active flag, hovered pane,
    /// last overlay state painted (to notify only on change), and the pane
    /// bounds recorded from `on_drag_move` for hit-testing in the root listener.
    file_drag_active: bool,
    file_drag_target: Option<DropPane>,
    file_drag_shown: (bool, Option<DropPane>),
    library_drop_bounds: Option<Bounds<Pixels>>,
    playlist_drop_bounds: Option<Bounds<Pixels>>,
    skin: Option<LoadedSkin>,
    editor: Option<SkinEditorState>,
    editor_name_input: Entity<InputState>,
    editor_id_input: Entity<InputState>,
    /// Optional skin metadata inputs (`author` / `description`, trimmed,
    /// empty clears to `None`) in the inspector's 스킨 정보 section.
    editor_author_input: Entity<InputState>,
    editor_description_input: Entity<InputState>,
    editor_text_input: Entity<InputState>,
    editor_fallback_input: Entity<InputState>,
    editor_element_id_input: Entity<InputState>,
    editor_resource_path_input: Entity<InputState>,
    editor_color_input: Entity<InputState>,
    editor_new_resource_input: Entity<InputState>,
    editor_color_name_input: Entity<InputState>,
    editor_resource_name_input: Entity<InputState>,
    editor_element_color_input: Entity<InputState>,
    editor_resource_src_input: Entity<InputState>,
    /// Template name for "save selected container as custom template".
    editor_template_name_input: Entity<InputState>,
    /// First click on a custom template's delete button arms it; second deletes.
    editor_template_confirm: Option<String>,
    editor_syncing_inputs: bool,
    editor_canvas_drag: Option<EditorCanvasDrag>,
    /// Container under the pointer during a Skin Maker move drag (Tauri
    /// `dropTargetId`): highlighted in the layer list with a "drop here" chip
    /// and the drop reparents the moved element on release.
    editor_drop_target: Option<String>,
    /// Window-space bounds `[x, y, w, h]` of the editor canvas, recorded by an
    /// `on_children_prepainted` listener so drag moves can convert the window
    /// pointer position into skin coordinates for container hit-testing.
    editor_canvas_bounds: Rc<Cell<Option<[f32; 4]>>>,
    editor_pan_drag: Option<EditorPanDrag>,
    track_menu: Option<TrackMenuState>,
    track_color_input: Entity<InputState>,
    pending_delete: Option<PendingDelete>,
    autostart_enabled: bool,
    portable_dir: PathBuf,
    default_dir: PathBuf,
    appearance_color_inputs: BTreeMap<&'static str, Entity<InputState>>,
    options_color_error: Option<String>,
    library_hidden: bool,
    playlist_hidden: bool,
    queue_menu_open: bool,
    m3u_input: Entity<InputState>,
    queue_query: String,
    queue_search: Entity<InputState>,
    /// Playlist "색 지정한 곡만 보기" toggle (Tauri `onlyColored`): restricts
    /// every playlist view to tracks with a custom background color and
    /// combines with the advanced search query (AND).
    queue_only_colored: bool,
    smart_name_input: Entity<InputState>,
    queue_sort_open: bool,
    smart_menu_open: bool,
    smart_rename_target: Option<String>,
    queue_sort_descending: bool,
    queue_sort_key: Option<SortKey>,
    eq_open: bool,
    eq_sliders: Vec<Entity<SliderState>>,
    options_open: bool,
    options_source_input: Entity<InputState>,
    options_confirm_clear: bool,
    options_confirm_delete_skin: Option<String>,
    knob_drag: Option<KnobDragState>,
    knob_tooltip: Option<KnobTooltip>,
    knob_focus: FocusHandle,
    /// Focusable app root: holds focus when no text input is active so the
    /// root key listener sees window shortcuts (Space play/pause, Ctrl+Q).
    root_focus: FocusHandle,
    knob_keyboard: Option<KnobKeyboardState>,
    knob_wheel_id: Option<String>,
    visualizer: Option<VisualizerRuntime>,
    visualizer_failed_id: Option<String>,
    /// Loaded AIMP analog VU meter for the active `vumeter` plugin (replaces
    /// the Spectrum slots / skinless visualizer while active).
    vu_analog: Option<vu_analog::AnalogVuRuntime>,
    vu_analog_failed_id: Option<String>,
    vu_menu: Option<VuMenuState>,
    /// Library sidebar splitter drag; on release persists `library_width`.
    sidebar_resize: Option<SidebarResize>,
    /// Popover opened by the `ui.openLayout` skin action (`layout_menu_anchor`
    /// stores the clicked button position; `None` falls back to top-right).
    layout_menu_open: bool,
    layout_menu_anchor: Option<(f32, f32)>,
    knob_wheel_accum: f32,
    vu_shown: [f32; 2],
    vu_peak: [f32; 2],
    vu_peak_until: [u64; 2],
    vu_clock: Instant,
    /// Per-element Animator clocks (keyed by element id) for the skin on
    /// screen; rebuilt every tick by `update_animator_clocks`.
    animator_clocks: HashMap<String, AnimatorClock>,
    library_covers: HashMap<String, Option<Arc<Image>>>,
    collapsed_library: BTreeSet<String>,
    /// Library grid view mode: false = folder tiles, true = track tiles.
    library_grid_tracks: bool,
    collapsed_queue: BTreeSet<String>,
    themes: Vec<Palette>,
    /// Bundled theme font files already handed to GPUI's text system.
    font_registry: FontBundleRegistry,
    /// Number of bundled font files per user theme id (`<themes>/<id>/fonts/`).
    theme_bundle_fonts: BTreeMap<String, usize>,
    theme_idx: usize,
    saved_theme_idx: usize,
    saved_theme_id: String,
    theme_mix_base: usize,
    theme_mix_accent: usize,
    theme_mix_ratio: f32,
    theme_mix_parts: MixParts,
    theme_mix_overrides: MixOverrides,
    theme_mix_slot: usize,
    theme_mix_color_input: Entity<InputState>,
    theme_mix_preview: Option<Palette>,
    theme_confirm_delete: Option<String>,
    themes_dir: PathBuf,
    remote_gallery: RemoteGalleryState,
    remote_plugins: PluginGalleryState,
    remote_theme_filter: Entity<InputState>,
    remote_plugin_filter: Entity<InputState>,
    plugin_confirm_delete: Option<String>,
    update_state: UpdateState,
    flags: Arc<UiShellFlags>,
    tray: Option<TrayHandle>,
    tray_tooltip: String,
    smtc: Option<SmtcBridge>,
    smtc_last_key: String,
    instance_guard: SingleInstanceGuard,
    start_hidden: bool,
    state_path: PathBuf,
    theme_warnings: Vec<String>,
    view: MarketView,
    search: Entity<InputState>,
    search_query: String,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    seek_preview: Option<f32>,
    position_ms: u64,
    duration_ms: u64,
    volume_before_mute: Option<f32>,
    spectrum: [f32; 32],
    cover_key: String,
    cover: Option<Arc<Image>>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MomsoryApp {
    pub fn new(
        mut core: AppCore,
        window: &mut Window,
        cx: &mut Context<Self>,
        themes_dir: PathBuf,
        state_path: PathBuf,
        portable_dir: PathBuf,
        default_dir: PathBuf,
        start_hidden: bool,
        instance_guard: SingleInstanceGuard,
    ) -> Self {
        let state = core.state();
        let initial_library_hidden = state.library_hidden;
        let initial_playlist_hidden = state.playlist_hidden;
        core.set_spectrum_active(true);
        let flags = Arc::new(UiShellFlags {
            hwnd: AtomicIsize::new(0),
            close_to_tray: AtomicBool::new(core.close_to_tray()),
            tray_active: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            tray_client: std::sync::Mutex::new(None),
            hide_balloon_shown: AtomicBool::new(false),
        });
        let _ = fs::create_dir_all(&themes_dir);
        let crate::palette::ThemeLibrary {
            mut themes,
            warnings: mut theme_warnings,
        } = load_themes(Some(&themes_dir));
        // Register bundled theme fonts first so the stack resolution below
        // can pick families that only exist inside a theme bundle.
        let mut font_registry = FontBundleRegistry::default();
        let (_, theme_bundle_fonts, bundle_warnings) =
            register_theme_bundle_fonts(cx, &themes, &themes_dir, &mut font_registry);
        theme_warnings.extend(bundle_warnings);
        resolve_theme_fonts(cx, &mut themes);
        let saved = load_prototype_state(&state_path);
        let saved_theme_idx = themes
            .iter()
            .position(|theme| theme.id == saved.active_theme)
            .unwrap_or(0);
        let saved_theme_id = themes
            .get(saved_theme_idx)
            .map(|theme| theme.id.to_string())
            .unwrap_or_default();
        let theme_idx = saved_theme_idx;
        if let Some(palette) = themes.get(theme_idx) {
            apply_to_gpui_kit(cx, palette);
        }
        let remote_plugins = {
            let plugins_dir = plugins_dir_for(&themes_dir);
            let index_url = remote_plugins::resolve_index_url();
            let mut gallery = PluginGalleryState {
                index_url: index_url.clone(),
                entries: Vec::new(),
                revoked_keys: Vec::new(),
                delegations: Vec::new(),
                query: String::new(),
                kind: None,
                sort: RemoteSort::Default,
                visible: REMOTE_PAGE_SIZE,
                loaded: false,
                from_cache: false,
                loading: false,
                installing: None,
                cancel: None,
                status: None,
                error: None,
            };
            if let Ok((index, _fetched_at)) =
                remote_plugins::load_cached_index(&plugins_dir, &index_url)
            {
                let count = index.plugins.len();
                gallery.revoked_keys = index.revoked_keys;
                gallery.delegations = index.delegations;
                gallery.entries = index.plugins;
                gallery.loaded = true;
                gallery.from_cache = true;
                gallery.status = Some(format!("오프라인 캐시 · {count}개 플러그인"));
            }
            gallery
        };
        let remote_gallery = {
            let index_url = remote_themes::resolve_index_url();
            let mut gallery = RemoteGalleryState {
                index_url: index_url.clone(),
                entries: Vec::new(),
                query: String::new(),
                mode: None,
                sort: RemoteSort::Default,
                visible: REMOTE_PAGE_SIZE,
                loaded: false,
                from_cache: false,
                loading: false,
                installing: None,
                cancel: None,
                status: None,
                error: None,
            };
            if let Ok((index, _fetched_at)) =
                remote_themes::load_cached_index(&themes_dir, &index_url)
            {
                let count = index.themes.len();
                gallery.entries = index.themes;
                gallery.loaded = true;
                gallery.from_cache = true;
                gallery.status = Some(format!("오프라인 캐시 · {count}개 테마"));
            }
            gallery
        };

        let volume_value = (state.volume * 100.0).round();
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(volume_value)
        });
        let initial_max = state
            .current_track
            .as_ref()
            .map(|track| track.duration_ms.max(1) as f32)
            .unwrap_or(1000.0);
        let seek = cx.new(|_| SliderState::new().min(0.0).max(initial_max).step(100.0));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("라이브러리 검색…"));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &search,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe(
            &seek,
            |this: &mut Self, _slider, event: &SliderEvent, cx| {
                if this.duration_ms == 0 {
                    return;
                }
                match event {
                    SliderEvent::Change(value) => {
                        let value = slider_value(*value).clamp(0.0, this.duration_ms as f32);
                        this.seek_preview = Some(value);
                        this.position_ms = value.round() as u64;
                        cx.notify();
                    }
                    SliderEvent::Release(value) => {
                        let value = slider_value(*value).clamp(0.0, this.duration_ms as f32);
                        this.seek_preview = None;
                        this.position_ms = value.round() as u64;
                        let _ = this.core.seek(this.position_ms);
                        cx.notify();
                    }
                }
            },
        ));
        subscriptions.push(cx.subscribe(
            &volume,
            |this: &mut Self, _slider, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    let ratio = (slider_value(*value) / 100.0).clamp(0.0, 1.0);
                    let _ = this.core.set_volume(ratio);
                    this.state.volume = ratio;
                    if ratio > 0.0 {
                        this.volume_before_mute = Some(ratio);
                    }
                    cx.notify();
                }
                SliderEvent::Release(_) => {}
            },
        ));

        let editor_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("스킨 이름"));
        let editor_id_input = cx.new(|cx| InputState::new(window, cx).placeholder("skin-id"));
        let editor_author_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("작성자 (선택)"));
        let editor_description_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("설명 (선택)"));
        let editor_text_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("표시할 텍스트"));
        let editor_fallback_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("바인딩이 비었을 때 표시"));
        let track_color_input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
        subscriptions.push(cx.subscribe_in(
            &track_color_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.apply_track_menu_custom_color(cx);
                }
            },
        ));
        let editor_element_id_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("element-id"));
        let editor_resource_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("이미지 파일 경로 (PNG/JPG/SVG/WEBP/GIF/BMP)")
        });
        let editor_color_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb · rgb() · rgba()"));
        subscriptions.push(cx.subscribe_in(
            &editor_color_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_apply_color_token(window, cx);
                }
            },
        ));
        let editor_new_resource_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("새 이미지 경로 (PNG/JPG/SVG/WEBP/GIF/BMP)")
        });
        subscriptions.push(cx.subscribe_in(
            &editor_new_resource_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_add_resource(window, cx);
                }
            },
        ));
        let editor_color_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("색상 토큰 이름"));
        subscriptions.push(cx.subscribe_in(
            &editor_color_name_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_rename_color_token(window, cx);
                }
            },
        ));
        let editor_resource_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("리소스 키 이름"));
        subscriptions.push(cx.subscribe_in(
            &editor_resource_name_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_rename_resource(window, cx);
                }
            },
        ));
        let editor_element_color_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("토큰 이름 또는 #rrggbb"));
        subscriptions.push(cx.subscribe_in(
            &editor_element_color_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_set_element_color(window, cx);
                }
            },
        ));
        let editor_resource_src_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("assets/file.png"));
        subscriptions.push(cx.subscribe_in(
            &editor_resource_src_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_apply_resource_src(window, cx);
                }
            },
        ));
        let editor_template_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("템플릿 이름"));
        subscriptions.push(cx.subscribe_in(
            &editor_template_name_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.editor_save_template(window, cx);
                }
            },
        ));
        let theme_mix_color_input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
        subscriptions.push(cx.subscribe_in(
            &theme_mix_color_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.apply_theme_mix_override(window, cx);
                }
            },
        ));
        let knob_focus = cx.focus_handle();
        let root_focus = cx.focus_handle();
        let watcher = FolderWatcher::spawn();
        subscriptions.push(cx.subscribe_in(
            &editor_element_id_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    this.editor_set_element_id(value, cx);
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("element-id");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_name_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    let changed = this
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.draft.name != value);
                    if changed {
                        this.editor_begin_input_edit("skin-name");
                        if let Some(editor) = this.editor.as_mut() {
                            editor.draft.name = value;
                            editor.error = None;
                            cx.notify();
                        }
                    }
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("skin-name");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_id_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    let changed = this
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.draft.id != value);
                    if changed {
                        this.editor_begin_input_edit("skin-id");
                        if let Some(editor) = this.editor.as_mut() {
                            editor.draft.id = value;
                            editor.error = None;
                            cx.notify();
                        }
                    }
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("skin-id");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_author_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    this.editor_set_optional_meta(value, true, cx);
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("skin-author");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_description_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    this.editor_set_optional_meta(value, false, cx);
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("skin-description");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_text_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    this.editor_set_text_field(value, true, cx);
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("text");
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &editor_fallback_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) && !this.editor_syncing_inputs {
                    let value = input.read(cx).value().to_string();
                    this.editor_set_text_field(value, false, cx);
                } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.editor_end_input_edit("fallback");
                }
            },
        ));

        let queue_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("검색 · artist:값 -제외"));
        subscriptions.push(cx.subscribe_in(
            &queue_search,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.queue_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        let remote_theme_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("원격 테마 검색…"));
        subscriptions.push(cx.subscribe_in(
            &remote_theme_filter,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if this.remote_gallery.query != value {
                        this.remote_gallery.query = value;
                        this.remote_gallery.visible = REMOTE_PAGE_SIZE;
                        cx.notify();
                    }
                }
            },
        ));
        let remote_plugin_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("원격 플러그인 검색…"));
        subscriptions.push(cx.subscribe_in(
            &remote_plugin_filter,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if this.remote_plugins.query != value {
                        this.remote_plugins.query = value;
                        this.remote_plugins.visible = REMOTE_PAGE_SIZE;
                        cx.notify();
                    }
                }
            },
        ));
        let smart_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("이름 (예: Rock 90s)"));
        subscriptions.push(cx.subscribe_in(
            &smart_name_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_smart_playlist(window, cx);
                }
            },
        ));

        let eq_sliders: Vec<Entity<SliderState>> = state
            .eq_gains
            .iter()
            .map(|gain| {
                cx.new(|_| {
                    SliderState::new()
                        .min(-12.0)
                        .max(12.0)
                        .step(0.5)
                        .default_value(*gain)
                })
            })
            .collect();
        for (band, slider) in eq_sliders.iter().enumerate() {
            subscriptions.push(cx.subscribe(
                slider,
                move |this: &mut Self, _slider, event: &SliderEvent, cx| {
                    let value = match event {
                        SliderEvent::Change(value) | SliderEvent::Release(value) => {
                            slider_value(*value)
                        }
                    }
                    .clamp(-12.0, 12.0);
                    let mut gains = this.state.eq_gains;
                    if (gains[band] - value).abs() < 0.001 {
                        return;
                    }
                    gains[band] = value;
                    this.state.eq_gains = gains;
                    if let Err(error) = this.core.set_eq_gains(gains) {
                        this.notice = Some(error);
                    }
                    cx.notify();
                },
            ));
        }
        let options_source_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("음악 폴더 경로 (예: C:\\Music)…"));

        let default_m3u_path = state_path
            .parent()
            .map(|dir| dir.join("playlists").join("momsory.m3u"))
            .unwrap_or_else(|| PathBuf::from("momsory.m3u"));
        let m3u_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("M3U 파일 경로…")
                .default_value(default_m3u_path.to_string_lossy().to_string())
        });
        subscriptions.push(cx.subscribe_in(
            &m3u_input,
            window,
            |this: &mut Self, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.import_queue_m3u(window, cx);
                }
            },
        ));

        let mut appearance_color_inputs: BTreeMap<&'static str, Entity<InputState>> =
            BTreeMap::new();
        for key in [
            "library-title",
            "library-track",
            "playlist-title",
            "playlist-track",
        ] {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this: &mut Self, _input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.apply_appearance_custom_color(key, window, cx);
                    }
                },
            ));
            appearance_color_inputs.insert(key, input);
        }
        let mut app = Self {
            core,
            state,
            skin: None,
            editor: None,
            editor_name_input,
            editor_id_input,
            editor_author_input,
            editor_description_input,
            editor_text_input,
            editor_fallback_input,
            editor_element_id_input,
            editor_resource_path_input,
            editor_color_input,
            editor_new_resource_input,
            editor_color_name_input,
            editor_resource_name_input,
            editor_element_color_input,
            editor_resource_src_input,
            editor_template_name_input,
            editor_template_confirm: None,
            knob_focus,
            root_focus,
            watcher,
            watch_synced: None,
            window_bounds_observed: None,
            window_bounds_saved: saved.window,
            window_bounds_save_at: None,
            scan_job: None,
            scan_add_label: "음악 폴더 추가",
            file_drag_active: false,
            file_drag_target: None,
            file_drag_shown: (false, None),
            library_drop_bounds: None,
            playlist_drop_bounds: None,
            editor_syncing_inputs: false,
            editor_canvas_drag: None,
            editor_drop_target: None,
            editor_canvas_bounds: Rc::new(Cell::new(None)),
            editor_pan_drag: None,
            track_menu: None,
            track_color_input,
            pending_delete: None,
            autostart_enabled: crate::autostart::is_enabled(),
            portable_dir,
            default_dir,
            appearance_color_inputs,
            options_color_error: None,
            library_hidden: initial_library_hidden,
            playlist_hidden: initial_playlist_hidden,
            queue_menu_open: false,
            m3u_input,
            queue_query: String::new(),
            queue_search,
            queue_only_colored: false,
            smart_name_input,
            queue_sort_open: false,
            smart_menu_open: false,
            smart_rename_target: None,
            queue_sort_descending: false,
            queue_sort_key: None,
            eq_open: false,
            eq_sliders,
            options_open: false,
            options_source_input,
            options_confirm_clear: false,
            options_confirm_delete_skin: None,
            knob_drag: None,
            knob_tooltip: None,
            knob_keyboard: None,
            knob_wheel_id: None,
            visualizer: None,
            visualizer_failed_id: None,
            vu_analog: None,
            vu_analog_failed_id: None,
            vu_menu: None,
            sidebar_resize: None,
            layout_menu_open: false,
            layout_menu_anchor: None,
            knob_wheel_accum: 0.0,
            vu_shown: [0.0; 2],
            vu_peak: [0.0; 2],
            vu_peak_until: [0; 2],
            vu_clock: Instant::now(),
            animator_clocks: HashMap::new(),
            library_covers: HashMap::new(),
            collapsed_library: BTreeSet::new(),
            library_grid_tracks: saved.library_grid_tracks,
            collapsed_queue: BTreeSet::new(),
            themes,
            font_registry,
            theme_bundle_fonts,
            remote_gallery,
            remote_plugins,
            remote_theme_filter,
            remote_plugin_filter,
            plugin_confirm_delete: None,
            update_state: UpdateState::default(),
            flags,
            tray: None,
            tray_tooltip: "momsory".to_string(),
            smtc: None,
            smtc_last_key: String::new(),
            instance_guard,
            start_hidden,
            theme_idx,
            saved_theme_idx,
            saved_theme_id,
            theme_mix_base: 0,
            theme_mix_accent: 1,
            theme_mix_ratio: 0.5,
            theme_mix_parts: MixParts::default(),
            theme_mix_overrides: MixOverrides::default(),
            theme_mix_slot: 0,
            theme_mix_color_input,
            theme_mix_preview: None,
            theme_confirm_delete: None,
            themes_dir,
            state_path,
            theme_warnings,
            view: MarketView::Player,
            search,
            search_query: String::new(),
            seek,
            volume,
            seek_preview: None,
            position_ms: 0,
            duration_ms: 0,
            volume_before_mute: None,
            spectrum: [0.0; 32],
            cover_key: String::new(),
            cover: None,
            notice: None,
            _subscriptions: subscriptions,
        };
        app.reload_skin(cx);
        app.ensure_library_covers();
        app.sync_from_state(window, cx);
        app.ensure_cover(cx);
        app.init_window_shell(window, cx);
        app.sync_theme_mix_color_input(window, cx);
        app.root_focus.focus(window, cx);
        // Deferred startup core: run the initial library scan on a background
        // thread (`momsory-scan`) so the window is responsive immediately.
        if app.state.scanning {
            let request = app.core.begin_scan();
            app.state = app.core.state();
            app.scan_job = Some(crate::scan::spawn_initial(request));
        }
        // Start watching the library sources without scheduling a full rescan
        // (the initial scan above already covered them); later source/watch
        // changes sync with `rescan: true`.
        let initial_watch = watch_sources(app.state.watch_folders, &app.state.sources);
        app.watcher.watch_initial(initial_watch.clone());
        app.watch_synced = Some(initial_watch);

        // Plays the role of Tauri's 30 Hz host loop: pump the audio engine and
        // push fresh state into the GPUI view.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TICK_MS))
                    .await;
                if this
                    .update_in(cx, |app, window, cx| app.on_tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        app
    }

    pub fn palette(&self) -> &Palette {
        if let Some(mixed) = self.theme_mix_preview.as_ref() {
            return mixed;
        }
        self.themes
            .get(self.theme_idx)
            .or_else(|| self.themes.first())
            .expect("at least one built-in theme")
    }

    fn sync_from_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = self.core.state();
        self.duration_ms = self
            .state
            .current_track
            .as_ref()
            .map(|track| track.duration_ms)
            .unwrap_or(0);
        if self.seek_preview.is_none() {
            self.position_ms = self.position_ms.min(self.duration_ms.max(0));
        }
        let volume_value = (self.state.volume * 100.0).round();
        self.volume.update(cx, |slider, cx| {
            let current = slider_value(slider.value());
            if (current - volume_value).abs() > 0.5 {
                slider.set_value(volume_value, window, cx);
            }
        });
        self.sync_seek_slider(window, cx);
        self.sync_eq_sliders(window, cx);
        self.ensure_library_covers();
    }

    fn sync_seek_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let max = self.duration_ms.max(1) as f32;
        let value = self
            .seek_preview
            .unwrap_or(self.position_ms as f32)
            .min(max);
        let dragging = self.seek_preview.is_some();
        self.seek.update(cx, |slider, cx| {
            if (slider.max_value() - max).abs() > 0.5 {
                slider.set_max(max, window, cx);
            }
            if !dragging {
                let current = slider_value(slider.value());
                if (current - value).abs() > 60.0 {
                    slider.set_value(value, window, cx);
                }
            }
        });
    }

    fn ensure_library_covers(&mut self) {
        let mut paths: Vec<String> = self
            .state
            .library_tracks
            .iter()
            .chain(self.state.queue.iter())
            .filter_map(|track| track.cover_path.clone())
            .collect();
        if let Some(path) = self
            .state
            .current_track
            .as_ref()
            .and_then(|track| track.cover_path.clone())
        {
            paths.push(path);
        }
        paths.sort();
        paths.dedup();
        for path in paths {
            if !self.library_covers.contains_key(&path) {
                let image = load_cover_image(&path);
                self.library_covers.insert(path, image);
            }
        }
    }

    fn cover_for_path(&self, path: Option<&str>) -> Option<Arc<Image>> {
        path.and_then(|path| self.library_covers.get(path).cloned().flatten())
    }

    fn ensure_cover(&mut self, cx: &mut Context<Self>) {
        let key = self
            .state
            .current_track
            .as_ref()
            .and_then(|track| track.cover_path.clone())
            .unwrap_or_default();
        if key == self.cover_key {
            return;
        }
        self.cover_key = key.clone();
        if !key.is_empty() && !self.library_covers.contains_key(&key) {
            let image = load_cover_image(&key);
            self.library_covers.insert(key.clone(), image);
        }
        self.cover = if key.is_empty() {
            None
        } else {
            self.library_covers.get(&key).cloned().flatten()
        };
        cx.notify();
    }

    fn set_library_view(&mut self, view: LibraryView, cx: &mut Context<Self>) {
        if self.state.library_view == view {
            return;
        }
        match self.core.set_library_view(view) {
            Ok(()) => self.state = self.core.state(),
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn toggle_library_folder(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed_library.remove(key) {
            self.collapsed_library.insert(key.to_string());
        }
        cx.notify();
    }

    fn toggle_queue_folder(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed_queue.remove(key) {
            self.collapsed_queue.insert(key.to_string());
        }
        cx.notify();
    }

    fn play_folder(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let first = self
            .state
            .library_tracks
            .iter()
            .find(|track| track.folder_key == key)
            .map(|track| track.path.clone());
        if let Some(path) = first {
            self.play_library_path(&path, window, cx);
        }
    }

    fn on_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_state.verifying {
            let shared = self
                .update_state
                .progress_shared
                .lock()
                .ok()
                .map(|guard| *guard);
            if let Some(shared) = shared {
                if self.update_state.progress != shared {
                    self.update_state.progress = shared;
                    cx.notify();
                }
            }
        }
        let tray_actions = self
            .tray
            .as_ref()
            .map(TrayHandle::take_actions)
            .unwrap_or_default();
        for action in tray_actions {
            match action {
                TrayAction::Show => {
                    let hwnd = self.flags.hwnd.load(Ordering::SeqCst);
                    single_instance::show_window(hwnd);
                }
                TrayAction::TogglePlay => self.toggle_play(window, cx),
                TrayAction::Next => self.step_track(true, window, cx),
                TrayAction::Prev => self.step_track(false, window, cx),
                TrayAction::Quit => {
                    self.quit_app(cx);
                    return;
                }
            }
        }
        let smtc_actions = self
            .smtc
            .as_ref()
            .map(SmtcBridge::take_actions)
            .unwrap_or_default();
        for action in smtc_actions {
            self.apply_smtc_action(action, window, cx);
        }
        let mut dirty = self.poll_scan_job(window, cx);
        if self.file_drag_active && !cx.has_active_drag() {
            self.file_drag_active = false;
            self.file_drag_target = None;
        }
        let drag_state = (self.file_drag_active, self.file_drag_target);
        if drag_state != self.file_drag_shown {
            self.file_drag_shown = drag_state;
            dirty = true;
        }
        let tick = self.core.tick();
        if let Some(state) = tick.state {
            self.state = state;
            self.duration_ms = self
                .state
                .current_track
                .as_ref()
                .map(|track| track.duration_ms)
                .unwrap_or(0);
            dirty = true;
        }
        if let Some(position) = tick.position {
            if self.seek_preview.is_none() {
                self.position_ms = position.position_ms;
                if position.duration_ms > 0 {
                    self.duration_ms = position.duration_ms;
                }
            }
            dirty = true;
        }
        if let Some(spectrum) = tick.spectrum {
            self.spectrum = spectrum;
            dirty = true;
        }
        if self.sync_and_apply_watch() {
            dirty = true;
        }
        self.track_window_bounds(window);
        let mut visualizer_dirty = self.sync_visualizer();
        if self.visualizer.is_some() {
            let mut failure: Option<(String, String)> = None;
            if let Some(runtime) = self.visualizer.as_mut() {
                // Drain `self.postMessage` output so the worker→host channel
                // stays bounded; the GPUI host has no consumer for plugin
                // messages yet (the web contract only paints returned
                // commands).
                let _outgoing = runtime.worker.poll_messages();
                // Push play/pause and current-track metadata to the plugin's
                // `onmessage`/`message` listeners whenever they change (GPUI
                // extension; the web bootstrap owns onmessage for frames).
                let host_message = visualizer_host_state(
                    self.state.status == PlaybackStatus::Playing,
                    self.state.current_track.as_ref(),
                );
                let host_key = host_message.to_string();
                if runtime.last_host_message.as_deref() != Some(host_key.as_str())
                    && runtime.worker.send_message(host_message)
                {
                    runtime.last_host_message = Some(host_key);
                }
                // Drain the in-flight frame result (if any) before deciding
                // whether to send the next frame; at most one stays in flight.
                match runtime.worker.poll() {
                    Some(Ok(commands)) => {
                        runtime.commands = commands;
                        runtime.frame_sent_at = None;
                        visualizer_dirty = true;
                    }
                    Some(Err(error)) => failure = Some((runtime.id.clone(), error)),
                    None => {}
                }
                if failure.is_none() {
                    if let Some(sent_at) = runtime.frame_sent_at {
                        if sent_at.elapsed() > WORKER_FRAME_TIMEOUT {
                            failure = Some((
                                runtime.id.clone(),
                                format!(
                                    "onFrame exceeded {} ms (worker abandoned)",
                                    WORKER_FRAME_TIMEOUT.as_millis()
                                ),
                            ));
                        }
                    } else {
                        let frame = VisualizerFrame {
                            bars: self.spectrum,
                            width: runtime.design_size[0],
                            height: runtime.design_size[1],
                            dpr: 1.0,
                            playing: self.state.status == PlaybackStatus::Playing,
                            time: runtime.started.elapsed().as_secs_f64(),
                        };
                        if runtime.worker.send_frame(frame) {
                            runtime.frame_sent_at = Some(Instant::now());
                        } else {
                            failure =
                                Some((runtime.id.clone(), "visualizer worker stopped".to_string()));
                        }
                    }
                }
            }
            if let Some((id, error)) = failure {
                self.visualizer = None;
                self.visualizer_failed_id = Some(id.clone());
                self.notice = Some(format!(
                    "시각화 플러그인 실행 실패: {id} — 기본 스펙트럼으로 전환"
                ));
                eprintln!("[visualizer] {id}: {error}");
                visualizer_dirty = true;
            }
        }
        self.sync_tray_tooltip();
        self.sync_smtc();
        let vu_dirty = self.update_vu_meters(tick.levels);
        // Analog VU meter needle ballistics (active `vumeter` plugin).
        let analog_vu_dirty = match self.vu_analog.as_mut() {
            Some(runtime) => runtime.tick(
                tick.levels,
                self.state.status == PlaybackStatus::Playing,
                Instant::now(),
            ),
            None => false,
        };
        // Per-element Animator clocks (live skin or the editor's draft).
        let animator_dirty = self.update_animator_clocks();
        // Expire a timed knob value tooltip (wheel / keyboard / drag release).
        let knob_tooltip_dirty = if self
            .knob_tooltip
            .as_ref()
            .is_some_and(|tooltip| tooltip.hide_at.is_some_and(|until| Instant::now() >= until))
        {
            self.knob_tooltip = None;
            true
        } else {
            false
        };
        self.ensure_cover(cx);
        self.sync_seek_slider(window, cx);
        if dirty
            || vu_dirty
            || visualizer_dirty
            || analog_vu_dirty
            || animator_dirty
            || knob_tooltip_dirty
        {
            cx.notify();
        }
    }

    /// Advances the per-element `Animator` clocks for the skin on screen: the
    /// editor draft while the Skin Maker is open, otherwise the live skin.
    /// Returns whether any visible frame or the set of running strips changed
    /// (drives `cx.notify`, so finished one-shot strips stop repainting).
    fn update_animator_clocks(&mut self) -> bool {
        let mut specs = Vec::new();
        if self.view == MarketView::Editor {
            if let Some(editor) = self.editor.as_ref() {
                collect_animator_specs(
                    &editor.draft.elements,
                    &self.state,
                    self.library_hidden,
                    self.playlist_hidden,
                    self.eq_open,
                    &mut specs,
                );
            }
        } else if let Some(loaded) = self.skin.as_ref() {
            collect_animator_specs(
                &loaded.bundle.skin.elements,
                &self.state,
                self.library_hidden,
                self.playlist_hidden,
                self.eq_open,
                &mut specs,
            );
        }
        let now = Instant::now();
        let mut next: HashMap<String, AnimatorClock> = HashMap::with_capacity(specs.len());
        for spec in specs {
            if !spec.running {
                // Inactive strips show frame 0 and restart when re-enabled.
                continue;
            }
            let clock = match self.animator_clocks.get(&spec.id) {
                Some(existing) if existing.matches(spec.fps, spec.frames, spec.loop_animation) => {
                    let mut clock = *existing;
                    clock.frame = clock.frame_at(now);
                    clock
                }
                _ => AnimatorClock::new(now, spec.fps, spec.frames, spec.loop_animation),
            };
            next.insert(spec.id, clock);
        }
        let changed = next.len() != self.animator_clocks.len()
            || next.iter().any(|(id, clock)| {
                self.animator_clocks.get(id).map(|old| old.frame) != Some(clock.frame)
            });
        self.animator_clocks = next;
        changed
    }

    /// Wires the Win32 window shell: publishes the HWND for single-instance
    /// activation, intercepts the title-bar close button (hide to tray while
    /// `closeToTray` is on and a tray icon exists), starts/removes the tray
    /// icon and optionally hides the window on `--hidden` launches.
    fn init_window_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = window_hwnd(window);
        if hwnd != 0 {
            self.flags.hwnd.store(hwnd, Ordering::SeqCst);
            self.instance_guard.publish_window(hwnd);
            // OS media controls (hardware media keys, Win+G / lock screen /
            // quick settings overlay) for this window.
            self.smtc = smtc::create(hwnd, smtc::prepare_fallback_cover());
        }
        let flags = self.flags.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            if flags.quitting.load(Ordering::SeqCst)
                || !flags.close_to_tray.load(Ordering::SeqCst)
                || !flags.tray_active.load(Ordering::SeqCst)
            {
                return true;
            }
            let hwnd = flags.hwnd.load(Ordering::SeqCst);
            if hwnd == 0 {
                return true;
            }
            single_instance::hide_window(hwnd);
            // First hide of this run: tell the user the app is still running
            // in the notification area (tray balloon, not shown again).
            if !flags.hide_balloon_shown.swap(true, Ordering::SeqCst) {
                if let Ok(guard) = flags.tray_client.lock() {
                    if let Some(client) = guard.as_ref() {
                        client.notify(
                            "momsory",
                            "트레이에서 실행 중입니다 — 아이콘을 클릭해 다시 열기",
                        );
                    }
                }
            }
            false
        });
        self.sync_tray(cx);
        if self.start_hidden && self.core.close_to_tray() && hwnd != 0 {
            cx.spawn_in(window, async move |_this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                single_instance::hide_window(hwnd);
            })
            .detach();
        }
    }

    /// Creates the tray icon when `closeToTray` is on and removes it when the
    /// option is turned off (with the option off the title-bar close exits).
    fn sync_tray(&mut self, cx: &mut Context<Self>) {
        let enabled = self.core.close_to_tray();
        self.flags.close_to_tray.store(enabled, Ordering::SeqCst);
        if enabled {
            if self.tray.is_none() {
                match TrayHandle::start() {
                    Ok(tray) => {
                        if let Ok(mut client) = self.flags.tray_client.lock() {
                            *client = Some(tray.client());
                        }
                        self.tray_tooltip = "momsory".to_string();
                        self.tray = Some(tray);
                        self.flags.tray_active.store(true, Ordering::SeqCst);
                        eprintln!("[tray] 트레이 아이콘 표시");
                    }
                    Err(error) => {
                        self.flags.tray_active.store(false, Ordering::SeqCst);
                        self.notice = Some(format!("트레이 아이콘 초기화 실패: {error}"));
                        eprintln!("[tray] 초기화 실패: {error}");
                    }
                }
            }
        } else if self.tray.take().is_some() {
            self.flags.tray_active.store(false, Ordering::SeqCst);
            if let Ok(mut client) = self.flags.tray_client.lock() {
                *client = None;
            }
            self.tray_tooltip = "momsory".to_string();
            eprintln!("[tray] 트레이 아이콘 제거 (종료 시 트레이 꺼짐)");
        }
        cx.notify();
    }

    /// Keeps the tray tooltip in sync with the now-playing track and status,
    /// e.g. `momsory — 재생 중: Title — Artist`. Pushes `NIM_MODIFY` only when
    /// the text actually changes.
    fn sync_tray_tooltip(&mut self) {
        let track = self.state.current_track.as_ref();
        let title = track.map(|track| track.title.as_str()).unwrap_or("");
        let artist = track
            .and_then(|track| track.artist.as_deref())
            .unwrap_or("");
        let tooltip = tray_tooltip_text(self.state.status, title, artist);
        if tooltip == self.tray_tooltip {
            return;
        }
        self.tray_tooltip = tooltip.clone();
        if let Ok(guard) = self.flags.tray_client.lock() {
            if let Some(client) = guard.as_ref() {
                client.set_tooltip(&tooltip);
            }
        }
    }

    /// Fully exits the app even when close-to-tray is enabled.
    fn quit_app(&mut self, cx: &mut Context<Self>) {
        self.flags.quitting.store(true, Ordering::SeqCst);
        cx.quit();
    }

    /// True when one of the app's text inputs currently owns keyboard focus.
    fn text_input_focused(&self, window: &Window, cx: &App) -> bool {
        let focused =
            |input: &Entity<InputState>| input.read(cx).focus_handle(cx).is_focused(window);
        [
            &self.editor_name_input,
            &self.editor_id_input,
            &self.editor_author_input,
            &self.editor_description_input,
            &self.editor_text_input,
            &self.editor_fallback_input,
            &self.editor_element_id_input,
            &self.editor_resource_path_input,
            &self.editor_color_input,
            &self.editor_new_resource_input,
            &self.editor_color_name_input,
            &self.editor_resource_name_input,
            &self.editor_element_color_input,
            &self.editor_resource_src_input,
            &self.track_color_input,
            &self.m3u_input,
            &self.queue_search,
            &self.smart_name_input,
            &self.options_source_input,
            &self.theme_mix_color_input,
            &self.remote_theme_filter,
            &self.remote_plugin_filter,
            &self.search,
        ]
        .into_iter()
        .any(focused)
            || self.appearance_color_inputs.values().any(focused)
    }

    /// Window-level keyboard shortcuts mirroring the web `App.svelte`
    /// keydown handler: Ctrl+Q quits (even while typing) and Space toggles
    /// play/pause when no text input has focus and no modifier is held.
    fn handle_global_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shortcut) = global_shortcut_for(
            &event.keystroke.key,
            &event.keystroke.modifiers,
            self.text_input_focused(window, cx),
        ) else {
            return;
        };
        match shortcut {
            GlobalShortcut::Quit => {
                cx.stop_propagation();
                self.quit_app(cx);
            }
            GlobalShortcut::TogglePlayback => {
                // Like the web handler's `!event.repeat`: holding Space must
                // not flip play/pause every repeat tick.
                if event.is_held {
                    return;
                }
                cx.stop_propagation();
                self.toggle_play(window, cx);
            }
        }
    }

    /// A left click that was not claimed by a text input (gpui-component
    /// inputs call `window.prevent_default()` on any click inside them) moves
    /// keyboard focus from the input back to the app root, like clicking
    /// outside a DOM input; this lets Space play/pause again after using the
    /// search box.
    fn release_text_input_focus_on_background_click(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.default_prevented() {
            return;
        }
        if self.text_input_focused(window, cx) {
            self.root_focus.focus(window, cx);
        }
    }

    /// Applies a command requested from the OS media overlay / media keys.
    fn apply_smtc_action(
        &mut self,
        action: SmtcAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SmtcAction::ResumeIfNotPlaying => {
                if self.state.status != PlaybackStatus::Playing {
                    self.toggle_play(window, cx);
                }
            }
            SmtcAction::PauseIfPlaying => {
                if self.state.status == PlaybackStatus::Playing {
                    self.toggle_play(window, cx);
                }
            }
            SmtcAction::Stop => {
                if self.state.status != PlaybackStatus::Stopped {
                    self.stop(window, cx);
                }
            }
            SmtcAction::Next => self.step_track(true, window, cx),
            SmtcAction::Previous => self.step_track(false, window, cx),
            SmtcAction::SeekRelative(delta_ms) => {
                let target = (self.position_ms as i64 + delta_ms).max(0) as u64;
                self.seek_from_smtc(target, window, cx);
            }
            SmtcAction::SeekTo(position_ms) => self.seek_from_smtc(position_ms, window, cx),
        }
        // Force the next tick to push the new state/position to the OS.
        self.smtc_last_key.clear();
    }

    fn seek_from_smtc(&mut self, target_ms: u64, window: &mut Window, cx: &mut Context<Self>) {
        let duration = self.duration_ms.max(
            self.state
                .current_track
                .as_ref()
                .map(|track| track.duration_ms)
                .unwrap_or(0),
        );
        let target = if duration > 0 {
            target_ms.min(duration)
        } else {
            target_ms
        };
        self.seek_preview = None;
        self.position_ms = target;
        if let Err(error) = self.core.seek(target) {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        cx.notify();
    }

    /// Pushes SMTC metadata/status whenever the status, track, repeat mode,
    /// queue length or displayed second changes (≈1 push/second while playing).
    fn sync_smtc(&mut self) -> bool {
        let Some(bridge) = self.smtc.as_mut() else {
            return false;
        };
        let track = self.state.current_track.as_ref();
        let key = format!(
            "{:?}\u{1f}{}\u{1f}{}\u{1f}{:?}\u{1f}{}\u{1f}{}",
            self.state.status,
            track.map(|track| track.path.as_str()).unwrap_or(""),
            track.map(|track| track.title.as_str()).unwrap_or(""),
            self.state.repeat_mode,
            self.state.queue.len(),
            self.position_ms / 1000,
        );
        if key == self.smtc_last_key {
            return false;
        }
        self.smtc_last_key = key;
        let update = SmtcUpdate::from_state(&self.state, self.position_ms);
        bridge.apply_update(update);
        true
    }

    /// Loads the active visualizer plugin when `PlayerState.active_visualizer`
    /// changes: `visualizer` plugins start the native Boa host, `vumeter`
    /// plugins load the AIMP analog VU meter bundle instead (and drop any JS
    /// runtime). A plugin that fails to load is remembered until another
    /// plugin is picked so the built-in spectrum stays visible without
    /// retrying every tick.
    /// Records an OS file drag move: the root listener (`pane == None`)
    /// derives the hovered pane from the pane bounds recorded by the sidebar /
    /// playlist listeners; a pane listener also refreshes its own bounds and
    /// claims the target when the pointer is inside it. Repainting is handled
    /// by the tick, which compares `(active, target)` with `file_drag_shown`.
    fn note_external_drag(
        &mut self,
        pane: Option<DropPane>,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
    ) {
        self.file_drag_active = true;
        let inside = bounds.contains(&position);
        match pane {
            Some(DropPane::Library) => {
                self.library_drop_bounds = Some(bounds);
                if inside {
                    self.file_drag_target = Some(DropPane::Library);
                }
            }
            Some(DropPane::Playlist) => {
                self.playlist_drop_bounds = Some(bounds);
                if inside {
                    self.file_drag_target = Some(DropPane::Playlist);
                }
            }
            None => {
                let rect = |bounds: Option<Bounds<Pixels>>| {
                    bounds.map(|bounds| {
                        (
                            bounds.origin.x.as_f32(),
                            bounds.origin.y.as_f32(),
                            bounds.size.width.as_f32(),
                            bounds.size.height.as_f32(),
                        )
                    })
                };
                self.file_drag_target = drop_target_in_rects(
                    (position.x.as_f32(), position.y.as_f32()),
                    rect(self.library_drop_bounds),
                    rect(self.playlist_drop_bounds),
                );
            }
        }
    }

    /// Finishes an OS file drop (`ExternalPaths`): drops on the library
    /// sidebar add library-only (`begin_library_scan`), drops on the playlist
    /// panel add playlist-only (`begin_playlist_scan`), and drops anywhere else
    /// show the web overlay's hint instead.
    fn finish_external_drop(
        &mut self,
        paths: &ExternalPaths,
        pane: Option<DropPane>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_drag_active = false;
        self.file_drag_target = None;
        self.library_drop_bounds = None;
        self.playlist_drop_bounds = None;
        let paths: Vec<String> = paths
            .paths()
            .iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect();
        if paths.is_empty() {
            cx.notify();
            return;
        }
        match pane {
            Some(pane) => self.start_drop_scan(&paths, pane),
            None => {
                self.notice = Some(
                    "음악 폴더/파일은 라이브러리 창 또는 재생목록 창 위에 놓아주세요".to_string(),
                );
            }
        }
        cx.notify();
    }

    fn start_drop_scan(&mut self, paths: &[String], pane: DropPane) {
        if self.scan_job.is_some() || self.state.scanning {
            self.notice = Some("이미 음악 스캔이 진행 중입니다".to_string());
            return;
        }
        let (request, label) = match pane {
            DropPane::Library => (self.core.begin_library_scan(paths), "라이브러리에 추가"),
            DropPane::Playlist => (self.core.begin_playlist_scan(paths), "재생목록에 추가"),
        };
        match request {
            Ok(request) => {
                self.state = self.core.state();
                self.scan_add_label = label;
                self.scan_job = Some(crate::scan::spawn_add(request));
                self.notice = Some("음악 스캔 중…".to_string());
            }
            Err(error) => self.notice = Some(error),
        }
    }

    /// Full-window drop overlay shown while an OS file drag hovers the window:
    /// the web `App.svelte` texts for library-only / playlist-only / generic
    /// targets. It is purely visual (no hitbox/occlude), so the sidebar and
    /// playlist `on_drop` targets underneath still receive the drop.
    fn render_file_drag_overlay(&self) -> AnyElement {
        let p = *self.palette();
        let (title, description) = file_drop_overlay_text(self.file_drag_target);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(0.0, 0.0, 0.0, 0.55))
            .child(
                v_flex()
                    .w(px(440.))
                    .gap(px(8.))
                    .p(px(18.))
                    .rounded(px(14.))
                    .bg(c(p.panel))
                    .border_2()
                    .border_color(c(p.accent))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(description),
                    ),
            )
            .into_any_element()
    }

    /// Drains scan-worker events: progress updates go to
    /// `AppCore::set_scan_progress`, the final outcome finishes the scan
    /// (`finish_background_scan` / `finish_add_paths_scan`) and refreshes the
    /// library state, covers and notice. Returns true when the UI should
    /// repaint.
    fn poll_scan_job(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.scan_job.as_ref() else {
            return false;
        };
        let mut events = Vec::new();
        while let Ok(event) = job.events.try_recv() {
            events.push(event);
        }
        if events.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut finished = false;
        for event in events {
            match event {
                ScanEvent::Progress { scanned, total } => {
                    self.core.set_scan_progress(scanned, total);
                    self.sync_from_state(window, cx);
                    changed = true;
                }
                ScanEvent::Initial { request, outcome } => {
                    let cancelled = outcome.cancelled;
                    let scanned = outcome.scanned;
                    let total = outcome.total;
                    let summary = self.core.finish_background_scan(&request, outcome);
                    self.sync_from_state(window, cx);
                    self.ensure_library_covers();
                    self.ensure_cover(cx);
                    self.notice = Some(if cancelled {
                        format!(
                            "스캔 취소됨: {scanned}/{total}곡 불러옴 (+{} -{} ~{})",
                            summary.added, summary.removed, summary.updated
                        )
                    } else {
                        format!(
                            "음악을 불러왔습니다: {}곡 (+{} -{} ~{})",
                            self.state.library_tracks.len(),
                            summary.added,
                            summary.removed,
                            summary.updated
                        )
                    });
                    finished = true;
                    changed = true;
                }
                ScanEvent::Add { request, outcome } => {
                    let cancelled = outcome.cancelled;
                    let added = self.core.finish_add_paths_scan(&request, outcome);
                    self.sync_from_state(window, cx);
                    self.ensure_library_covers();
                    self.ensure_cover(cx);
                    self.notice = Some(if cancelled {
                        format!("{} 취소: {added}곡 불러옴", self.scan_add_label)
                    } else {
                        format!("{}: {added}곡 불러옴", self.scan_add_label)
                    });
                    finished = true;
                    changed = true;
                }
            }
        }
        if finished {
            self.scan_job = None;
        }
        changed
    }

    /// `스캔 취소`: sets the scan worker's cooperative cancel flag; the worker
    /// stops at the next file boundary and the partial result is applied.
    fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.scan_job.as_ref() else {
            return;
        };
        if !job.cancel.swap(true, Ordering::SeqCst) {
            self.notice = Some("스캔 취소 중…".to_string());
            cx.notify();
        }
    }

    /// Full-width banner shown below the titlebar while `state.scanning`:
    /// `음악을 불러오는 중… N / total곡 (P%)`, progress bar and `스캔 취소`.
    fn render_scan_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let (scanned, total) = self
            .state
            .scan_progress
            .as_ref()
            .map(|progress| (progress.scanned, progress.total))
            .unwrap_or((0, 0));
        let ratio = if total > 0 {
            (scanned as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let label = if total > 0 {
            format!(
                "음악을 불러오는 중… {scanned} / {total}곡 ({}%)",
                (ratio * 100.0).round() as u32
            )
        } else {
            "음악을 불러오는 중…".to_string()
        };
        h_flex()
            .w_full()
            .flex_none()
            .px(px(14.))
            .py(px(8.))
            .gap(px(12.))
            .items_center()
            .bg(c(p.panel_alt))
            .border_b_1()
            .border_color(c(p.border))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.text))
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .max_w(px(360.))
                    .h(px(5.))
                    .rounded(px(99.))
                    .overflow_hidden()
                    .bg(c(p.control))
                    .child(
                        div()
                            .h_full()
                            .w(relative(ratio))
                            .rounded(px(99.))
                            .bg(c(p.accent)),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("scan-cancel")
                    .flex_none()
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .bg(c(p.panel))
                    .border_1()
                    .border_color(c(p.border))
                    .cursor_pointer()
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.cancel_scan(cx);
                    }))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child("스캔 취소"),
                    ),
            )
            .into_any_element()
    }

    /// Keeps the folder watcher in sync with `watchFolders` + the source list
    /// and applies debounced filesystem batches from the UI thread. Returns
    /// true when the library changed and the UI should repaint.
    fn sync_and_apply_watch(&mut self) -> bool {
        // Hold watcher batches while a background scan is running (the scan
        // applies the authoritative library; queued batches flush afterwards).
        if self.scan_job.is_some() || self.state.scanning {
            return false;
        }
        let desired = watch_sources(self.state.watch_folders, &self.state.sources);
        if self.watch_synced.as_ref() != Some(&desired) {
            self.watcher.sync(desired.clone());
            self.watch_synced = Some(desired);
        }
        let updates = self.watcher.drain_updates();
        if updates.is_empty() {
            return false;
        }
        let mut changed = false;
        for update in updates {
            let summary = if update.full || update.paths.is_empty() {
                self.core.rescan_sources()
            } else {
                self.core.apply_fs_changes(&update.paths)
            };
            if summary.changed {
                self.state = self.core.state();
                self.ensure_library_covers();
                self.notice = Some(format!(
                    "폴더 변경 반영: +{} -{} ~{}",
                    summary.added, summary.removed, summary.updated
                ));
                changed = true;
            }
        }
        changed
    }

    fn sync_visualizer(&mut self) -> bool {
        let active = self.state.active_visualizer.clone();
        let active_kind = active.as_ref().and_then(|id| {
            self.state
                .plugins
                .iter()
                .find(|plugin| &plugin.id == id)
                .map(|plugin| plugin.kind.clone())
        });
        if active_kind.as_deref() == Some("vumeter") {
            let mut changed = false;
            if self.visualizer.take().is_some() {
                changed = true;
            }
            self.visualizer_failed_id = None;
            let current = self
                .vu_analog
                .as_ref()
                .map(|runtime| runtime.plugin_id.clone());
            if active == current {
                return changed;
            }
            self.vu_menu = None;
            self.vu_analog = None;
            if self.vu_analog_failed_id == active {
                return changed;
            }
            self.vu_analog_failed_id = None;
            let Some(id) = active.clone() else {
                return true;
            };
            let loaded = self.core.get_vumeter_skins(&id).and_then(|response| {
                vu_analog::AnalogVuRuntime::from_response(id.clone(), response)
            });
            match loaded {
                Ok(runtime) => {
                    self.vu_analog = Some(runtime);
                    changed = true;
                }
                Err(error) => {
                    self.notice = Some(format!(
                        "VU 미터를 불러오지 못했습니다: {id} — 기본 스펙트럼으로 전환"
                    ));
                    eprintln!("[vumeter] {id}: {error}");
                    self.vu_analog_failed_id = Some(id);
                    changed = true;
                }
            }
            return changed;
        }
        let mut changed = false;
        if self.vu_analog.take().is_some() {
            changed = true;
        }
        self.vu_menu = None;
        self.vu_analog_failed_id = None;
        let current = self.visualizer.as_ref().map(|runtime| runtime.id.clone());
        if active == current {
            return changed;
        }
        if current.is_none() && active.is_some() && self.visualizer_failed_id == active {
            return changed;
        }
        self.visualizer_failed_id = None;
        let Some(id) = active else {
            self.visualizer = None;
            return true;
        };
        match self
            .core
            .get_visualizer_script(&id)
            .and_then(VisualizerWorker::start)
        {
            Ok(worker) => {
                self.visualizer = Some(VisualizerRuntime {
                    id,
                    worker,
                    commands: Vec::new(),
                    started: Instant::now(),
                    design_size: [DESIGN_WIDTH, DESIGN_HEIGHT],
                    frame_sent_at: None,
                    last_host_message: None,
                });
                true
            }
            Err(error) => {
                self.notice = Some(format!(
                    "시각화 플러그인을 불러오지 못했습니다: {id} — 기본 스펙트럼으로 전환"
                ));
                eprintln!("[visualizer] {id}: {error}");
                self.visualizer = None;
                self.visualizer_failed_id = Some(id);
                true
            }
        }
    }

    /// Re-lists `plugins/vumeter` skins (picking up `.zip` / folder skins
    /// dropped in while the app runs) and opens the right-click skin menu.
    fn open_vu_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(plugin_id) = self
            .vu_analog
            .as_ref()
            .map(|runtime| runtime.plugin_id.clone())
        else {
            return;
        };
        let refreshed = self.core.get_vumeter_skins(&plugin_id).ok();
        if let Some(runtime) = self.vu_analog.as_mut() {
            if let Some(response) = refreshed {
                runtime.skins = response.skins;
                runtime.active_skin = response.active_skin;
            }
        }
        self.vu_menu = Some(VuMenuState { x, y });
        cx.notify();
    }

    /// Switches the active AIMP analog VU skin (`AppCore::set_vumeter_skin`
    /// persists it), rebuilding the runtime from the new bundle and snapping
    /// the needles to its minimum angle like the web component does on a
    /// skin change.
    fn select_vu_skin(&mut self, skin_id: &str, cx: &mut Context<Self>) {
        self.vu_menu = None;
        let Some(plugin_id) = self
            .vu_analog
            .as_ref()
            .map(|runtime| runtime.plugin_id.clone())
        else {
            return;
        };
        match self.core.set_vumeter_skin(&plugin_id, skin_id) {
            Ok(bundle) => {
                let skins = self
                    .vu_analog
                    .as_ref()
                    .map(|runtime| runtime.skins.clone())
                    .unwrap_or_default();
                let name = bundle.name.clone();
                let active_skin = bundle.id.clone();
                match vu_analog::AnalogVuRuntime::from_bundle(
                    plugin_id,
                    active_skin.clone(),
                    skins,
                    bundle,
                    Instant::now(),
                ) {
                    Ok(runtime) => {
                        self.vu_analog = Some(runtime);
                        self.notice = Some(format!("VU 미터 스킨: {name} ({active_skin})"));
                    }
                    Err(error) => {
                        self.notice = Some(format!("VU 미터 스킨을 불러오지 못했습니다: {error}"));
                    }
                }
            }
            Err(error) => {
                self.notice = Some(format!("VU 미터 스킨 변경 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// Builds the analog VU meter stage (background + face/needle/glass
    /// panels, or the fitted slot inside a skin's Spectrum square). `None`
    /// keeps the built-in spectrum / LED VU meter.
    fn analog_vu_element(
        &self,
        slot: bool,
        avail_width: f32,
        avail_height: f32,
        id: SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let runtime = self.vu_analog.as_ref()?;
        let p = *self.palette();
        let (aspect_w, aspect_h) = if runtime.single {
            (
                runtime.left.image_width.max(1) as f32,
                runtime.left.image_height.max(1) as f32,
            )
        } else {
            (vu_analog::DUAL_STAGE_WIDTH, vu_analog::DUAL_STAGE_HEIGHT)
        };
        let (stage_w, stage_h) = if slot {
            let scale = (avail_width / aspect_w).min(avail_height / aspect_h);
            (
                (aspect_w * scale).floor().max(1.0),
                (aspect_h * scale).floor().max(1.0),
            )
        } else if runtime.single {
            let height = 96.0_f32;
            (height * aspect_w / aspect_h, height)
        } else {
            let width = 311.0_f32;
            (width, width * aspect_h / aspect_w)
        };
        let bg_color = parse_css_color("#0b0d11").unwrap_or(c(p.bg));
        let mut stage = div()
            .id(id)
            .relative()
            .flex_none()
            .w(px(stage_w))
            .h(px(stage_h))
            .rounded(px(if slot { 3.0 } else { 8.0 }))
            .overflow_hidden()
            .bg(bg_color)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.open_vu_menu(event.position.x.as_f32(), event.position.y.as_f32(), cx);
                }),
            );
        if let (Some(background), Some((bg_w, bg_h))) =
            (&runtime.background, runtime.background_size)
        {
            if bg_w > 0 && bg_h > 0 {
                let drawn_h = stage_w * bg_h as f32 / bg_w as f32;
                let top = -(drawn_h - stage_h) * 0.5;
                stage = stage.child(
                    img(background.clone())
                        .absolute()
                        .left(px(0.))
                        .top(px(top))
                        .w(px(stage_w))
                        .h(px(drawn_h))
                        .object_fit(ObjectFit::Fill),
                );
            }
        }
        let panel_element = |panel: &vu_analog::AnalogPanel| -> AnyElement {
            let mut node = div()
                .relative()
                .flex_1()
                .h_full()
                .min_w(px(0.))
                .overflow_hidden()
                .child(
                    img(panel.face.clone())
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Fill),
                )
                .child(
                    img(panel.needle.clone())
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Fill),
                );
            if let Some(glass) = &panel.glass {
                node = node.child(
                    img(glass.clone())
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Fill),
                );
            }
            node.into_any_element()
        };
        let mut panels = div().absolute().inset_0().flex();
        panels = panels.child(panel_element(&runtime.left));
        if let Some(right) = &runtime.right {
            panels = panels.child(panel_element(right));
        }
        stage = stage.child(panels);
        if runtime.single {
            stage = stage.child(
                div()
                    .absolute()
                    .right(px(6.))
                    .bottom(px(4.))
                    .font(palette_mono_font(&p))
                    .text_size(px(8.))
                    .text_color(Hsla::from(rgb(0xffffff)).opacity(0.5))
                    .child(runtime.active_skin.clone()),
            );
        }
        Some(stage.into_any_element())
    }

    /// Analog VU meter fitted into a declarative skin's Spectrum rect.
    fn analog_vu_overlay(&self, rect: [f32; 4], cx: &mut Context<Self>) -> Option<AnyElement> {
        self.vu_analog.as_ref()?;
        let id = SharedString::from(format!(
            "skin-analog-vu-{}-{}",
            rect[0] as i32, rect[1] as i32
        ));
        let stage = self.analog_vu_element(true, rect[2], rect[3], id, cx)?;
        Some(
            div()
                .absolute()
                .left(px(rect[0]))
                .top(px(rect[1]))
                .w(px(rect[2]))
                .h(px(rect[3]))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(stage)
                .into_any_element(),
        )
    }

    /// Native canvas that replays the active visualizer plugin's draw commands
    /// over the skin's `Spectrum` element rect; `None` keeps the built-in bars.
    /// Native canvas replaying the active visualizer plugin's last commands at
    /// a fixed size (used by the skin's Spectrum rect and the skinless card).
    fn visualizer_canvas(&self, width: f32, height: f32) -> Option<AnyElement> {
        let runtime = self.visualizer.as_ref()?;
        let commands = runtime.commands.clone();
        let design = runtime.design_size;
        let p = *self.palette();
        let fallback = c(p.accent_alt);
        Some(
            div()
                .w(px(width))
                .h(px(height))
                .flex_none()
                .overflow_hidden()
                .child(
                    canvas(
                        |_bounds, _window, _cx| {},
                        move |bounds, _state, window, cx| {
                            paint_visualizer(window, cx, bounds, &commands, design, fallback);
                        },
                    )
                    .size_full(),
                )
                .into_any_element(),
        )
    }

    fn visualizer_overlay(&self, rect: [f32; 4]) -> Option<AnyElement> {
        self.visualizer.as_ref()?;
        let canvas = self.visualizer_canvas(rect[2], rect[3])?;
        Some(
            div()
                .id("skin-visualizer-plugin")
                .absolute()
                .left(px(rect[0]))
                .top(px(rect[1]))
                .w(px(rect[2]))
                .h(px(rect[3]))
                .overflow_hidden()
                .child(canvas)
                .into_any_element(),
        )
    }

    fn play_library_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.play_library_path(path) {
            self.notice = Some(error);
        } else {
            self.position_ms = 0;
            self.seek_preview = None;
            self.notice = None;
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn play_queue_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.play_index(index) {
            self.notice = Some(error);
        } else {
            self.position_ms = 0;
            self.seek_preview = None;
            self.notice = None;
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = match self.state.status {
            PlaybackStatus::Stopped => {
                if let Some(index) = self.state.current_index {
                    self.core.play_index(index).map(|_| ())
                } else if let Some(first) = self.state.queue.first() {
                    let path = first.path.clone();
                    self.core
                        .play_index(0)
                        .map(|_| ())
                        .or_else(|_| self.core.play_library_path(&path).map(|_| ()))
                } else if let Some(first) = self.state.library_tracks.first() {
                    let path = first.path.clone();
                    self.core.play_library_path(&path)
                } else {
                    Ok(())
                }
            }
            _ => self.core.toggle_pause(),
        };
        if let Err(error) = result {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn step_track(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let result = if next {
            self.core.next_track()
        } else {
            self.core.prev_track()
        };
        if let Err(error) = result {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.stop() {
            self.notice = Some(error);
        }
        self.position_ms = 0;
        self.seek_preview = None;
        self.sync_from_state(window, cx);
        cx.notify();
    }

    fn toggle_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.state.volume > 0.0 {
            self.volume_before_mute = Some(self.state.volume);
            0.0
        } else {
            self.volume_before_mute.unwrap_or(0.7)
        };
        if self.core.set_volume(target).is_ok() {
            self.state.volume = target;
            self.volume.update(cx, |slider, cx| {
                slider.set_value(target * 100.0, window, cx)
            });
        }
        cx.notify();
    }

    fn apply_theme_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(theme) = self.themes.get(index).copied() {
            self.theme_idx = index;
            apply_to_gpui_kit(cx, &theme);
        }
    }

    fn clear_mix_preview(&mut self, cx: &mut Context<Self>) {
        if self.theme_mix_preview.take().is_some() {
            let index = self.theme_idx.min(self.themes.len().saturating_sub(1));
            if let Some(theme) = self.themes.get(index).copied() {
                apply_to_gpui_kit(cx, &theme);
            }
        }
    }

    fn persist_theme_state(&self) -> Result<(), String> {
        let state = PrototypeState {
            active_theme: self.saved_theme_id.clone(),
            library_grid_tracks: self.library_grid_tracks,
            window: self.window_bounds_saved,
        };
        let json = serde_json::to_string_pretty(&state).map_err(|error| error.to_string())?;
        fs::write(&self.state_path, json).map_err(|error| error.to_string())
    }

    /// Observes `window.window_bounds()` each tick and persists geometry to
    /// `gpui-state.json` once it has been stable for [`WINDOW_SAVE_DEBOUNCE`]
    /// (so a drag/resize writes once at the end instead of every frame).
    fn track_window_bounds(&mut self, window: &Window) {
        let observed = saved_bounds_from_window(window.window_bounds());
        if self.window_bounds_observed == Some(observed) {
            if let Some(save_at) = self.window_bounds_save_at {
                if Instant::now() >= save_at {
                    self.window_bounds_save_at = None;
                    if self.window_bounds_saved != Some(observed) {
                        self.window_bounds_saved = Some(observed);
                        if let Err(error) = self.persist_theme_state() {
                            eprintln!("[window-state] 저장 실패: {error}");
                        }
                    }
                }
            }
            return;
        }
        self.window_bounds_observed = Some(observed);
        self.window_bounds_save_at = Some(Instant::now() + WINDOW_SAVE_DEBOUNCE);
    }

    /// Switches the library grid between folder tiles and individual track
    /// tiles and persists the choice in `gpui-state.json` (the same file as
    /// the saved theme).
    fn toggle_library_grid_tracks(&mut self, cx: &mut Context<Self>) {
        self.library_grid_tracks = !self.library_grid_tracks;
        if let Err(error) = self.persist_theme_state() {
            self.notice = Some(format!("그리드 설정 저장 실패: {error}"));
        } else if self.library_grid_tracks {
            self.notice = Some(
                "라이브러리 그리드: 트랙 타일 — 클릭 재생 · ⋮⋮ 끌어서 같은 폴더 안 순서 변경 · 타일 끌어 재생목록 추가"
                    .to_string(),
            );
        } else {
            self.notice = Some("라이브러리 그리드: 폴더 타일".to_string());
        }
        cx.notify();
    }

    /// Header button shown in grid view: `폴더` / `트랙` switches the grid
    /// between folder cover tiles and individual track tiles.
    fn library_grid_mode_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let tracks = self.library_grid_tracks;
        Button::new(SharedString::from("lib-grid-mode"))
            .compact()
            .secondary()
            .icon(if tracks {
                IconName::Music2
            } else {
                IconName::Folder
            })
            .label(if tracks { "트랙" } else { "폴더" })
            .tooltip(if tracks {
                "그리드 타일: 트랙 (클릭하면 폴더 타일로 전환)"
            } else {
                "그리드 타일: 폴더 (클릭하면 트랙 타일로 전환)"
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.toggle_library_grid_tracks(cx);
            }))
            .into_any_element()
    }

    /// Glint-style "Try it on": applies the theme live without saving it.
    fn preview_theme(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.themes.len() {
            return;
        }
        self.clear_mix_preview(cx);
        self.apply_theme_index(index, cx);
        let theme = *self.palette();
        self.notice = Some(if self.theme_idx == self.saved_theme_idx {
            format!("저장된 테마: {}", theme.name)
        } else {
            format!(
                "Try on: {} — Keep it으로 유지, Take it off로 되돌리기",
                theme.name
            )
        });
        cx.notify();
    }

    /// Glint-style "Keep it": saves the previewed theme (or the current Mix)
    /// for the next launch; mixed themes are written as user theme JSON first.
    fn keep_theme(&mut self, cx: &mut Context<Self>) {
        if let Some(mixed) = self.theme_mix_preview.clone() {
            let json = theme_to_json(&mixed);
            let dir = self.themes_dir.clone();
            let path = dir.join(format!("{}.json", mixed.id));
            let result = fs::create_dir_all(&dir)
                .map_err(|error| error.to_string())
                .and_then(|_| fs::write(&path, json).map_err(|error| error.to_string()));
            match result {
                Ok(()) => {
                    self.reload_themes_keeping(Some(mixed.id), cx);
                    if let Some(index) = self.themes.iter().position(|theme| theme.id == mixed.id) {
                        self.saved_theme_idx = index;
                        self.saved_theme_id = mixed.id.to_string();
                        self.theme_idx = index;
                        self.theme_mix_preview = None;
                        self.theme_confirm_delete = None;
                        self.notice = Some(match self.persist_theme_state() {
                            Ok(()) => format!(
                                "Mix 테마 저장(Keep it): {} ({}) → {}",
                                mixed.name,
                                mixed.id,
                                path.display()
                            ),
                            Err(error) => {
                                format!("테마 파일은 저장했지만 상태 저장 실패: {error}")
                            }
                        });
                    } else {
                        self.theme_mix_preview = None;
                        self.notice =
                            Some("Mix 테마를 저장했지만 목록에서 찾지 못했습니다".to_string());
                    }
                }
                Err(error) => self.notice = Some(format!("Mix 테마 저장 실패: {error}")),
            }
            cx.notify();
            return;
        }
        let theme = *self.palette();
        self.saved_theme_idx = self.theme_idx;
        self.saved_theme_id = theme.id.to_string();
        self.notice = Some(match self.persist_theme_state() {
            Ok(()) => format!(
                "테마 유지(Keep it): {} · 다음 실행에도 유지됩니다",
                theme.name
            ),
            Err(error) => format!("테마 저장 실패: {error}"),
        });
        cx.notify();
    }

    /// Glint-style "Take it off": restores the last kept theme.
    fn take_off_theme(&mut self, cx: &mut Context<Self>) {
        self.clear_mix_preview(cx);
        let saved = self
            .saved_theme_idx
            .min(self.themes.len().saturating_sub(1));
        self.apply_theme_index(saved, cx);
        let theme = *self.palette();
        self.notice = Some(format!("Try on 취소 — 저장된 테마: {}", theme.name));
        cx.notify();
    }

    /// Reloads built-in themes plus `<config>/themes/*.json` (drop-in user themes).
    fn reload_themes(&mut self, cx: &mut Context<Self>) {
        self.theme_mix_preview = None;
        self.reload_themes_keeping(None, cx);
    }

    fn reload_themes_keeping(&mut self, keep_id: Option<&str>, cx: &mut Context<Self>) {
        let current_id = keep_id
            .map(str::to_string)
            .unwrap_or_else(|| self.palette().id.to_string());
        let mut library = load_themes(Some(&self.themes_dir));
        let mut warnings = std::mem::take(&mut library.warnings);
        let mut themes = std::mem::take(&mut library.themes);
        // New bundle folders (installed / imported / dropped in by hand) are
        // registered before resolving stacks, so their families are visible.
        let (_, theme_bundle_fonts, bundle_warnings) =
            register_theme_bundle_fonts(cx, &themes, &self.themes_dir, &mut self.font_registry);
        warnings.extend(bundle_warnings);
        if themes.is_empty() {
            self.notice = Some("테마를 불러오지 못했습니다".to_string());
            cx.notify();
            return;
        }
        resolve_theme_fonts(cx, &mut themes);
        self.themes = themes;
        self.theme_bundle_fonts = theme_bundle_fonts;
        self.saved_theme_idx = self
            .themes
            .iter()
            .position(|theme| theme.id == self.saved_theme_id)
            .unwrap_or(0);
        self.saved_theme_id = self.themes[self.saved_theme_idx].id.to_string();
        self.theme_idx = self
            .themes
            .iter()
            .position(|theme| theme.id == current_id)
            .unwrap_or(self.saved_theme_idx);
        let active = *self.palette();
        apply_to_gpui_kit(cx, &active);
        self.theme_warnings = warnings;
        self.theme_confirm_delete = None;
        self.notice = Some(if self.theme_warnings.is_empty() {
            format!("테마 {}개 불러옴", self.themes.len())
        } else {
            format!(
                "테마 {}개 불러옴 · 경고 {}개 ({})",
                self.themes.len(),
                self.theme_warnings.len(),
                self.theme_warnings.first().cloned().unwrap_or_default()
            )
        });
        cx.notify();
    }

    fn cycle_theme_mix(&mut self, direction: i32, base: bool, cx: &mut Context<Self>) {
        let len = self.themes.len();
        if len == 0 {
            return;
        }
        let slot = if base {
            &mut self.theme_mix_base
        } else {
            &mut self.theme_mix_accent
        };
        let current = (*slot).min(len - 1) as i32;
        *slot = (current + direction).rem_euclid(len as i32) as usize;
        self.clear_mix_preview(cx);
        cx.notify();
    }

    fn adjust_theme_mix_ratio(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (((self.theme_mix_ratio + delta).clamp(0.1, 0.9)) * 10.0).round() / 10.0;
        if (next - self.theme_mix_ratio).abs() < 0.001 {
            return;
        }
        self.theme_mix_ratio = next;
        if self.theme_mix_preview.is_some() {
            self.start_theme_mix(cx);
        } else {
            cx.notify();
        }
    }

    fn set_theme_mix_part(
        &mut self,
        part: &'static str,
        mode: MixPartMode,
        cx: &mut Context<Self>,
    ) {
        if self.theme_mix_parts.mode(part) == mode {
            return;
        }
        self.theme_mix_parts.set(part, mode);
        if self.theme_mix_preview.is_some() {
            self.start_theme_mix(cx);
        } else {
            cx.notify();
        }
    }

    fn start_theme_mix(&mut self, cx: &mut Context<Self>) {
        let len = self.themes.len();
        if len == 0 {
            return;
        }
        let base = self.themes[self.theme_mix_base.min(len - 1)];
        let accent = self.themes[self.theme_mix_accent.min(len - 1)];
        let mixed = mix_palettes_custom(
            &base,
            &accent,
            self.theme_mix_ratio,
            self.theme_mix_parts,
            &self.theme_mix_overrides,
        );
        apply_to_gpui_kit(cx, &mixed);
        let override_note = if self.theme_mix_overrides.is_empty() {
            String::new()
        } else {
            self.theme_mix_overrides.summary()
        };
        self.notice = Some(format!(
            "Mix Try on: {} · {}%{} — Keep it으로 사용자 테마 저장, Take it off로 취소",
            mixed.name,
            (self.theme_mix_ratio * 100.0).round() as i32,
            override_note
        ));
        self.theme_mix_preview = Some(mixed);
        cx.notify();
    }

    /// Color of `key` in the current Mix (preview if present, otherwise the
    /// blend that `Mix Try on` would produce right now).
    fn theme_mix_slot_color(&self, key: &str) -> Option<u32> {
        if let Some(preview) = self.theme_mix_preview.as_ref() {
            return mix_slot_get(preview, key);
        }
        let len = self.themes.len();
        if len == 0 {
            return None;
        }
        let base = self.themes[self.theme_mix_base.min(len - 1)];
        let accent = self.themes[self.theme_mix_accent.min(len - 1)];
        let mixed = mix_palettes_custom(
            &base,
            &accent,
            self.theme_mix_ratio,
            self.theme_mix_parts,
            &self.theme_mix_overrides,
        );
        mix_slot_get(&mixed, key)
    }

    /// Pre-fills the override input with the slot's current color (override
    /// if one exists, otherwise the blended color).
    fn sync_theme_mix_color_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = MIX_SLOT_KEYS[self.theme_mix_slot.min(MIX_SLOT_KEYS.len() - 1)];
        let value = self
            .theme_mix_overrides
            .get(key)
            .or_else(|| self.theme_mix_slot_color(key))
            .map(|value| format!("#{value:06x}"))
            .unwrap_or_default();
        self.theme_mix_color_input
            .update(cx, |input, cx| input.set_value(value, window, cx));
    }

    /// Cycles the single slot targeted by the override row. With a Mix
    /// preview active the input shows the preview's actual color for that slot.
    fn cycle_theme_mix_slot(
        &mut self,
        direction: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = MIX_SLOT_KEYS.len();
        let current = self.theme_mix_slot.min(len - 1) as i32;
        self.theme_mix_slot = (current + direction).rem_euclid(len as i32) as usize;
        self.sync_theme_mix_color_input(window, cx);
        cx.notify();
    }

    /// Applies the typed `#rgb`/`#rrggbb` color as an override on the selected
    /// slot and immediately (re)starts the Mix preview so the change is live.
    fn apply_theme_mix_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = MIX_SLOT_KEYS[self.theme_mix_slot.min(MIX_SLOT_KEYS.len() - 1)];
        let raw = self
            .theme_mix_color_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(normalized) = normalize_hex_input(&raw) else {
            self.notice = Some(format!(
                "색상 형식이 올바르지 않습니다: '{raw}' — #rgb 또는 #rrggbb"
            ));
            cx.notify();
            return;
        };
        let Some(value) = u32::from_str_radix(normalized.trim_start_matches('#'), 16).ok() else {
            self.notice = Some(format!("색상 형식이 올바르지 않습니다: '{raw}'"));
            cx.notify();
            return;
        };
        self.theme_mix_overrides.set(key, value);
        self.start_theme_mix(cx);
        self.theme_mix_color_input.update(cx, |input, cx| {
            input.set_value(normalized.clone(), window, cx)
        });
        self.notice = Some(format!(
            "Mix 단일 색상 덮어쓰기: {key} {normalized} — Try on 중 · Keep it으로 저장, Take it off로 취소"
        ));
        cx.notify();
    }

    /// Removes the override for the selected slot (re-blends if previewing).
    fn clear_theme_mix_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = MIX_SLOT_KEYS[self.theme_mix_slot.min(MIX_SLOT_KEYS.len() - 1)];
        if !self.theme_mix_overrides.remove(key) {
            self.notice = Some(format!("{key} 슬롯에는 덮어쓴 색상이 없습니다"));
            cx.notify();
            return;
        }
        if self.theme_mix_preview.is_some() {
            self.start_theme_mix(cx);
            self.notice = Some(format!("Mix 덮어쓰기 해제: {key}"));
        }
        self.sync_theme_mix_color_input(window, cx);
        cx.notify();
    }

    fn copy_theme_json(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(theme) = self.themes.get(index).copied() else {
            return;
        };
        let json = theme_to_json(&theme);
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        self.notice = Some(format!(
            "테마 JSON을 클립보드에 복사했습니다: {} ({})",
            theme.name, theme.id
        ));
        cx.notify();
    }

    fn import_theme_clipboard(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(text) = text else {
            self.notice = Some(
                "클립보드에 텍스트가 없습니다 — 테마 JSON을 복사한 뒤 다시 시도하세요".to_string(),
            );
            cx.notify();
            return;
        };
        self.import_theme_text(&text, cx);
    }

    /// Shared import path for clipboard JSON and picked `.json` files.
    fn import_theme_text(&mut self, text: &str, cx: &mut Context<Self>) {
        match import_theme_json(text, &self.themes_dir) {
            Ok(theme) => {
                let id = theme.id.to_string();
                let name = theme.name.to_string();
                self.theme_mix_preview = None;
                self.reload_themes_keeping(Some(&id), cx);
                if let Some(index) = self.themes.iter().position(|item| item.id == id) {
                    self.theme_idx = index;
                    let active = self.themes[index];
                    apply_to_gpui_kit(cx, &active);
                    self.notice = Some(format!(
                        "테마 가져오기 완료: {name} ({id}) — Try on 중 · Keep it으로 유지"
                    ));
                }
            }
            Err(error) => self.notice = Some(format!("테마 가져오기 실패: {error}")),
        }
        cx.notify();
    }

    /// Native open dialog → reads the chosen theme JSON file and imports it
    /// through the same validator as clipboard import (dedupes the file id).
    fn import_theme_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = file_dialog::open_files(
            window_hwnd(window),
            "테마 JSON 파일 열기",
            THEME_JSON_FILTERS,
            Some(self.themes_dir.clone()),
            false,
        );
        self.run_file_dialog(window, cx, outcome, |app, paths, _window, cx| {
            let Some(path) = paths.first() else {
                return;
            };
            match std::fs::read_to_string(path) {
                Ok(text) => app.import_theme_text(&text, cx),
                Err(error) => {
                    app.notice = Some(format!(
                        "테마 파일을 읽을 수 없습니다 ({}): {error}",
                        path.display()
                    ));
                    cx.notify();
                }
            }
        });
    }

    /// Native filtered save dialog → writes the currently shown theme
    /// (preview mixed theme, remote Try-on, ...) as portable theme JSON.
    fn export_theme_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = *self.palette();
        let json = theme_to_json(&active);
        let directory = self.themes_dir.clone();
        let suggested = format!("{}.json", active.id);
        let outcome = file_dialog::save_file(
            window_hwnd(window),
            "테마 JSON 파일 저장",
            THEME_JSON_FILTERS,
            "json",
            Some(directory),
            Some(suggested),
        );
        self.run_file_dialog(window, cx, outcome, move |app, paths, _window, cx| {
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                path
            } else {
                path.with_extension("json")
            };
            match std::fs::write(&path, json) {
                Ok(()) => {
                    app.notice = Some(format!("테마 JSON 파일 저장: {}", path.display()));
                }
                Err(error) => {
                    app.notice = Some(format!("테마 JSON 파일 저장 실패: {error}"));
                }
            }
            cx.notify();
        });
    }

    fn delete_theme(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(theme) = self.themes.get(index).copied() else {
            return;
        };
        if is_builtin_theme(theme.id) {
            return;
        }
        let id = theme.id.to_string();
        if self.theme_confirm_delete.as_deref() != Some(id.as_str()) {
            self.theme_confirm_delete = Some(id);
            cx.notify();
            return;
        }
        self.theme_confirm_delete = None;
        let path = self.themes_dir.join(format!("{id}.json"));
        let bundle_dir = self.themes_dir.join(&id);
        // `<id>.json` (optionally with a sidecar `<id>/fonts/` bundle) or a
        // `<id>/theme.json` bundle folder: remove whichever exists and drop
        // the bundle folder with it.
        let result = if path.is_file() {
            fs::remove_file(&path)
        } else if bundle_dir.join("theme.json").is_file() {
            fs::remove_dir_all(&bundle_dir)
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "테마 파일이 없습니다",
            ))
        };
        match result {
            Ok(()) => {
                if bundle_dir.is_dir() {
                    let _ = fs::remove_dir_all(&bundle_dir);
                }
                let was_saved = self.saved_theme_id == id;
                let was_active = self.theme_mix_preview.is_none() && self.palette().id == id;
                self.theme_mix_preview = None;
                self.reload_themes_keeping(None, cx);
                if was_saved || was_active {
                    let _ = self.persist_theme_state();
                }
                self.notice = Some(format!("사용자 테마 삭제됨: {id}"));
            }
            Err(error) => self.notice = Some(format!("테마 삭제 실패: {error}")),
        }
        cx.notify();
    }

    /// Starts fetching the remote index on GPUI's background executor; the UI
    /// thread stays responsive (status shows `불러오는 중…`) and the result is
    /// applied in [`Self::finish_refresh_remote_themes`].
    fn refresh_remote_themes(&mut self, cx: &mut Context<Self>) {
        if self.remote_gallery.loading {
            return;
        }
        let url = remote_themes::resolve_index_url();
        self.remote_gallery.index_url = url.clone();
        self.remote_gallery.loading = true;
        self.remote_gallery.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_gallery.cancel = Some(cancel.clone());
        self.remote_gallery.status = Some("원격 인덱스를 불러오는 중…".to_string());
        let themes_dir = self.themes_dir.clone();
        let task = cx.background_executor().spawn(async move {
            remote_themes::fetch_index_cancellable(&url, &themes_dir, Some(&cancel))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| app.finish_refresh_remote_themes(outcome, cx));
        })
        .detach();
        cx.notify();
    }

    /// Asks the in-flight remote theme index fetch to stop (the background
    /// WinHTTP read loop notices at its next check, within one timeout).
    fn cancel_refresh_remote_themes(&mut self, cx: &mut Context<Self>) {
        let Some(cancel) = self.remote_gallery.cancel.as_ref() else {
            return;
        };
        if self.remote_gallery.loading && !cancel.swap(true, Ordering::Relaxed) {
            self.notice = Some("원격 테마 새로고침 취소 중…".to_string());
            cx.notify();
        }
    }

    /// Asks the in-flight remote theme download to stop; nothing is installed.
    fn cancel_install_remote_theme(&mut self, cx: &mut Context<Self>) {
        let Some(cancel) = self.remote_gallery.cancel.as_ref() else {
            return;
        };
        if self.remote_gallery.installing.is_some() && !cancel.swap(true, Ordering::Relaxed) {
            self.notice = Some("원격 테마 받기 취소 중…".to_string());
            cx.notify();
        }
    }

    fn finish_refresh_remote_themes(
        &mut self,
        outcome: Result<remote_themes::IndexFetch, String>,
        cx: &mut Context<Self>,
    ) {
        self.remote_gallery.loading = false;
        self.remote_gallery.cancel = None;
        if let Err(error) = &outcome {
            if remote_themes::is_cancelled_error(error) {
                self.remote_gallery.error = None;
                self.remote_gallery.status = Some("원격 테마 새로고침 취소됨".to_string());
                self.notice = Some("원격 테마 새로고침 취소됨".to_string());
                cx.notify();
                return;
            }
        }
        match outcome {
            Ok(fetch) => {
                let remote_themes::IndexFetch {
                    index,
                    from_cache,
                    warning,
                } = fetch;
                let ThemeIndex {
                    name,
                    themes: entries,
                    ..
                } = index;
                let count = entries.len();
                self.remote_gallery.entries = entries;
                self.remote_gallery.loaded = true;
                self.remote_gallery.from_cache = from_cache;
                self.remote_gallery.error = None;
                self.remote_gallery.status = Some(if from_cache {
                    format!(
                        "오프라인 캐시 사용 · {count}개 테마{}",
                        warning
                            .map(|warning| format!(" ({warning})"))
                            .unwrap_or_default()
                    )
                } else {
                    format!("{name} · {count}개 테마")
                });
                self.notice = Some(format!(
                    "원격 테마 인덱스 불러옴: {count}개{}",
                    if from_cache { " (캐시)" } else { "" }
                ));
            }
            Err(error) => {
                self.remote_gallery.loaded = true;
                self.remote_gallery.error = Some(error.clone());
                self.notice = Some(format!("원격 테마 인덱스 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// Downloads and installs one remote theme off the UI thread; at most one
    /// install runs at a time (`installing` drives the card button label).
    fn install_remote_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.remote_gallery.installing.is_some() {
            return;
        }
        let Some(entry) = self
            .remote_gallery
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        let index_url = self.remote_gallery.index_url.clone();
        let themes_dir = self.themes_dir.clone();
        let id_owned = entry.id.clone();
        self.remote_gallery.installing = Some(id_owned.clone());
        self.remote_gallery.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_gallery.cancel = Some(cancel.clone());
        let task = cx.background_executor().spawn(async move {
            remote_themes::download_theme_cancellable(
                &index_url,
                &entry,
                &themes_dir,
                Some(&cancel),
            )
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_install_remote_theme(id_owned, outcome, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_install_remote_theme(
        &mut self,
        id: String,
        outcome: Result<remote_themes::InstalledTheme, String>,
        cx: &mut Context<Self>,
    ) {
        self.remote_gallery.installing = None;
        self.remote_gallery.cancel = None;
        if let Err(error) = &outcome {
            if remote_themes::is_cancelled_error(error) {
                self.remote_gallery.error = None;
                self.notice = Some(format!("원격 테마 받기 취소됨: {id}"));
                cx.notify();
                return;
            }
        }
        match outcome {
            Ok(installed) => {
                self.remote_gallery.error = None;
                self.theme_mix_preview = None;
                self.reload_themes_keeping(Some(&installed.id), cx);
                if let Some(index) = self.themes.iter().position(|item| item.id == installed.id) {
                    self.theme_idx = index;
                    let active = self.themes[index];
                    apply_to_gpui_kit(cx, &active);
                    self.notice = Some(format!(
                        "원격 테마 받음: {} ({}){} — Try on 중 · Keep it으로 유지",
                        active.name,
                        installed.id,
                        if installed.fonts > 0 {
                            format!(" · 번들 폰트 {}개 등록", installed.fonts)
                        } else {
                            String::new()
                        }
                    ));
                }
            }
            Err(error) => {
                self.remote_gallery.error = Some(error.clone());
                self.notice = Some(format!("원격 테마 받기 실패: {id}: {error}"));
            }
        }
        cx.notify();
    }

    /// Runs a native filtered file dialog (already started on its worker
    /// thread by [`file_dialog`]) and forwards the picked paths to `on_done`
    /// on the UI thread. Cancellation does nothing; errors become a notice.
    /// The result slot is polled with a 50 ms timer while the dialog thread
    /// runs its own modal loop, so the UI thread keeps pumping messages.
    fn run_file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        outcome: file_dialog::DialogOutcome,
        on_done: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let result = loop {
                if let Some(result) = outcome.take() {
                    break result;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            };
            let _ = this.update_in(cx, |app, window, cx| match result {
                Ok(Some(paths)) if !paths.is_empty() => on_done(app, paths, window, cx),
                Ok(_) => {}
                Err(error) => {
                    app.notice = Some(format!("파일 대화상자 오류: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Runs GPUI's native open dialog (`IFileOpenDialog` via the platform)
    /// and forwards the picked paths (if any) back on the UI thread. Used for
    /// folder pickers, where no file-type filter applies.
    fn prompt_paths(
        &mut self,
        window: &mut Window,
        options: PathPromptOptions,
        cx: &mut Context<Self>,
        on_picked: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let receiver = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |app, window, cx| match result {
                Ok(Ok(Some(paths))) if !paths.is_empty() => on_picked(app, paths, window, cx),
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    app.notice = Some(format!("파일 대화상자 오류: {error}"));
                    cx.notify();
                }
                Err(_) => {
                    app.notice = Some("파일 대화상자가 취소되었습니다".to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Native multi-folder picker for Options → 음악 폴더.
    fn options_browse_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_paths(
            window,
            PathPromptOptions {
                files: false,
                directories: true,
                multiple: true,
                prompt: Some("음악 폴더 선택".into()),
            },
            cx,
            |app, paths, window, cx| {
                let paths: Vec<String> = paths
                    .iter()
                    .map(|path| path.to_string_lossy().to_string())
                    .collect();
                app.add_music_paths(paths, window, cx);
            },
        );
    }

    /// Adds one or more music folders/files through a background
    /// `momsory-add-scan` thread (`begin_add_scan` + `run_add_paths_scan` +
    /// `finish_add_paths_scan` in the tick) so large folders never block the
    /// window; the banner shows progress and `스캔 취소`.
    fn add_music_paths(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            self.notice = Some("추가할 음악 폴더가 없습니다".to_string());
            cx.notify();
            return;
        }
        if self.scan_job.is_some() || self.state.scanning {
            self.notice = Some("이미 음악 스캔이 진행 중입니다".to_string());
            cx.notify();
            return;
        }
        match self.core.begin_library_scan(&paths) {
            Ok(request) => {
                self.state = self.core.state();
                self.options_source_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.scan_add_label = "음악 폴더 추가";
                self.scan_job = Some(crate::scan::spawn_add(request));
                self.notice = Some("음악 폴더 스캔 중…".to_string());
                cx.notify();
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    /// Native image picker that fills the Skin Maker "리소스 교체" input and
    /// applies it immediately.
    fn editor_browse_resource_replace(
        &mut self,
        resource_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = resource_key.to_string();
        let outcome = file_dialog::open_files(
            window_hwnd(window),
            "교체할 이미지 파일 선택",
            SKIN_IMAGE_FILTERS,
            None,
            false,
        );
        self.run_file_dialog(window, cx, outcome, move |app, paths, window, cx| {
            let Some(path) = paths.first() else {
                return;
            };
            let text = path.to_string_lossy().to_string();
            app.editor_resource_path_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            app.editor_replace_resource(&key, cx);
        });
    }

    /// Native image picker that fills the Skin Maker "리소스 추가" input and
    /// adds the image immediately.
    fn editor_browse_resource_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = file_dialog::open_files(
            window_hwnd(window),
            "추가할 이미지 파일 선택",
            SKIN_IMAGE_FILTERS,
            None,
            false,
        );
        self.run_file_dialog(window, cx, outcome, |app, paths, window, cx| {
            let Some(path) = paths.first() else {
                return;
            };
            let text = path.to_string_lossy().to_string();
            app.editor_new_resource_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            app.editor_add_resource(window, cx);
        });
    }

    /// Native "save as" dialog for the queue M3U export.
    fn m3u_browse_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.m3u_input.read(cx).value().trim().to_string();
        let current_path = std::path::Path::new(&current);
        let directory = current_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
            .map(std::path::Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = current_path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("momsory.m3u")
            .to_string();
        let outcome = file_dialog::save_file(
            window_hwnd(window),
            "M3U 재생목록 저장",
            M3U_FILTERS,
            "m3u",
            Some(directory),
            Some(suggested),
        );
        self.run_file_dialog(window, cx, outcome, |app, paths, window, cx| {
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let text = path.to_string_lossy().to_string();
            app.m3u_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            app.export_queue_m3u(cx);
            let _ = window;
        });
    }

    /// Native filtered file picker for the queue M3U import.
    fn m3u_browse_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = file_dialog::open_files(
            window_hwnd(window),
            "M3U 파일 열기",
            M3U_FILTERS,
            None,
            false,
        );
        self.run_file_dialog(window, cx, outcome, |app, paths, window, cx| {
            let Some(path) = paths.first() else {
                return;
            };
            let text = path.to_string_lossy().to_string();
            app.m3u_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            app.import_queue_m3u(window, cx);
        });
    }

    /// Checks the updater manifest on the background executor.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_state.loading || self.update_state.verifying {
            return;
        }
        self.update_state.loading = true;
        self.update_state.error = None;
        self.update_state.staged = None;
        self.update_state.install_error = None;
        self.update_state.progress = None;
        let endpoint = updater::resolve_endpoint();
        let target = updater::platform_key();
        let task = cx
            .background_executor()
            .spawn(async move { updater::check_update_from(&endpoint, target) });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| app.finish_update_check(outcome, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_update_check(
        &mut self,
        outcome: Result<Option<UpdateInfo>, String>,
        cx: &mut Context<Self>,
    ) {
        self.update_state.loading = false;
        self.update_state.checked = true;
        match outcome {
            Ok(info) => {
                self.update_state.error = None;
                self.notice = Some(match info.as_ref() {
                    Some(info) => format!(
                        "업데이트 발견: v{} (현재 v{})",
                        info.version, info.current_version
                    ),
                    None => format!("최신 버전입니다: v{}", updater::CURRENT_VERSION),
                });
                self.update_state.info = info;
            }
            Err(error) => {
                self.update_state.info = None;
                self.update_state.error = Some(error.clone());
                self.notice = Some(format!("업데이트 확인 실패: {error}"));
            }
        }
        cx.notify();
    }

    fn open_update_url(&mut self, url: String, cx: &mut Context<Self>) {
        if updater::open_url(&url) {
            self.notice = Some(format!("브라우저에서 설치 파일 URL을 열었습니다: {url}"));
        } else {
            self.notice = Some(format!("URL을 열 수 없습니다: {url}"));
        }
        cx.notify();
    }

    /// Downloads the installer for the discovered update on the background
    /// executor with live progress and verifies its minisign signature
    /// (`MOMSORY_UPDATER_PUBKEY` overrides the key for local testing).
    fn download_update(&mut self, cx: &mut Context<Self>) {
        if self.update_state.verifying || self.update_state.loading {
            return;
        }
        let Some(info) = self.update_state.info.clone() else {
            return;
        };
        let path = updater::installer_path(&info);
        let pubkey = updater::configured_public_key();
        let signature = info.signature.clone();
        let progress_shared = self.update_state.progress_shared.clone();
        if let Ok(mut guard) = progress_shared.lock() {
            *guard = Some((0, None));
        }
        self.update_state.verifying = true;
        self.update_state.progress = Some((0, None));
        self.update_state.install_error = None;
        self.update_state.staged = None;
        let version = info.version.clone();
        let announced_version = info.version.clone();
        let url = info.url.clone();
        let require_signed_version = updater::require_signed_version();
        let task = cx.background_executor().spawn(async move {
            let progress = progress_shared.clone();
            let result = updater::download_installer(
                &url,
                &path,
                &signature,
                &pubkey,
                &announced_version,
                require_signed_version,
                &mut move |downloaded, total| {
                    if let Ok(mut guard) = progress.lock() {
                        *guard = Some((downloaded, total));
                    }
                },
            );
            result.map(|bytes| (path, bytes))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_update_download(version, outcome, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_update_download(
        &mut self,
        version: String,
        outcome: Result<(PathBuf, u64), String>,
        cx: &mut Context<Self>,
    ) {
        self.update_state.verifying = false;
        self.update_state.progress = None;
        if let Ok(mut guard) = self.update_state.progress_shared.lock() {
            *guard = None;
        }
        match outcome {
            Ok((path, bytes)) => {
                self.update_state.install_error = None;
                self.update_state.staged = Some(StagedUpdate {
                    version: version.clone(),
                    path,
                    bytes,
                });
                self.notice = Some(format!(
                    "업데이트 검증 완료: v{version} · {} · '설치 시작'으로 설치 파일 실행",
                    format_update_bytes(bytes)
                ));
            }
            Err(error) => {
                self.update_state.staged = None;
                self.update_state.install_error = Some(error.clone());
                self.notice = Some(format!("업데이트 다운로드/검증 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// Starts the verified installer (`/P /UPDATE`, like the Tauri updater)
    /// and exits the app so the installer can replace files.
    fn launch_staged_update(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.update_state.staged.take() else {
            return;
        };
        match updater::launch_installer(&staged.path) {
            Ok(pid) => {
                self.notice = Some(format!(
                    "설치 파일을 실행했습니다 (PID {pid}) · 앱을 종료합니다"
                ));
                self.quit_app(cx);
            }
            Err(error) => {
                self.update_state.staged = Some(staged);
                self.update_state.install_error = Some(error.clone());
                self.notice = Some(format!("설치 파일 실행 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn plugins_dir(&self) -> PathBuf {
        plugins_dir_for(&self.themes_dir)
    }

    /// Fetches the remote plugin index on the background executor (same
    /// offline-cache fallback as the theme gallery).
    fn refresh_remote_plugins(&mut self, cx: &mut Context<Self>) {
        if self.remote_plugins.loading {
            return;
        }
        let url = remote_plugins::resolve_index_url();
        self.remote_plugins.index_url = url.clone();
        self.remote_plugins.loading = true;
        self.remote_plugins.error = None;
        self.remote_plugins.status = Some("원격 플러그인 인덱스를 불러오는 중…".to_string());
        let plugins_dir = self.plugins_dir();
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_plugins.cancel = Some(cancel.clone());
        let task = cx.background_executor().spawn(async move {
            remote_plugins::fetch_index_cancellable(&url, &plugins_dir, Some(&cancel))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| app.finish_refresh_remote_plugins(outcome, cx));
        })
        .detach();
        cx.notify();
    }

    /// Asks the in-flight remote plugin index fetch to stop.
    fn cancel_refresh_remote_plugins(&mut self, cx: &mut Context<Self>) {
        let Some(cancel) = self.remote_plugins.cancel.as_ref() else {
            return;
        };
        if self.remote_plugins.loading && !cancel.swap(true, Ordering::Relaxed) {
            self.notice = Some("원격 플러그인 인덱스 새로고침 취소 중…".to_string());
            cx.notify();
        }
    }

    /// Asks the in-flight remote plugin package download to stop; nothing is
    /// installed when cancelled.
    fn cancel_install_remote_plugin(&mut self, cx: &mut Context<Self>) {
        let Some(cancel) = self.remote_plugins.cancel.as_ref() else {
            return;
        };
        if self.remote_plugins.installing.is_some() && !cancel.swap(true, Ordering::Relaxed) {
            self.notice = Some("원격 플러그인 설치 취소 중…".to_string());
            cx.notify();
        }
    }

    fn finish_refresh_remote_plugins(
        &mut self,
        outcome: Result<remote_plugins::IndexFetch, String>,
        cx: &mut Context<Self>,
    ) {
        self.remote_plugins.loading = false;
        self.remote_plugins.cancel = None;
        if let Err(error) = &outcome {
            if remote_themes::is_cancelled_error(error) {
                self.remote_plugins.error = None;
                self.remote_plugins.status =
                    Some("원격 플러그인 인덱스 새로고침 취소됨".to_string());
                self.notice = Some("원격 플러그인 인덱스 새로고침 취소됨".to_string());
                cx.notify();
                return;
            }
        }
        match outcome {
            Ok(fetch) => {
                let remote_plugins::IndexFetch {
                    index,
                    from_cache,
                    warning,
                } = fetch;
                let remote_plugins::PluginIndex {
                    name,
                    revoked_keys,
                    delegations,
                    plugins: entries,
                    ..
                } = index;
                let count = entries.len();
                self.remote_plugins.revoked_keys = revoked_keys;
                self.remote_plugins.delegations = delegations;
                self.remote_plugins.entries = entries;
                self.remote_plugins.loaded = true;
                self.remote_plugins.from_cache = from_cache;
                self.remote_plugins.error = None;
                self.remote_plugins.status = Some(if from_cache {
                    format!(
                        "오프라인 캐시 사용 · {count}개 플러그인{}",
                        warning
                            .map(|warning| format!(" ({warning})"))
                            .unwrap_or_default()
                    )
                } else {
                    format!("{name} · {count}개 플러그인")
                });
                self.notice = Some(format!(
                    "원격 플러그인 인덱스 불러옴: {count}개{}",
                    if from_cache { " (캐시)" } else { "" }
                ));
            }
            Err(error) => {
                self.remote_plugins.loaded = true;
                self.remote_plugins.error = Some(error.clone());
                self.notice = Some(format!("원격 플러그인 인덱스 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// Downloads, hash-checks and unpacks a remote plugin package on the
    /// background executor; the UI thread validates/writes it through
    /// `AppCore::install_user_plugin` in `finish_install_remote_plugin`.
    fn install_remote_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.remote_plugins.installing.is_some() || self.remote_plugins.loading {
            return;
        }
        let Some(entry) = self
            .remote_plugins
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        let index_url = self.remote_plugins.index_url.clone();
        let revoked = self.remote_plugins.revoked_keys.clone();
        let delegations = self.remote_plugins.delegations.clone();
        let id_owned = entry.id.clone();
        self.remote_plugins.installing = Some(id_owned.clone());
        self.remote_plugins.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_plugins.cancel = Some(cancel.clone());
        let task = cx.background_executor().spawn(async move {
            remote_plugins::fetch_plugin_package_cancellable(
                &index_url,
                &entry,
                &revoked,
                &delegations,
                Some(&cancel),
            )
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                app.finish_install_remote_plugin(id_owned, outcome, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_install_remote_plugin(
        &mut self,
        id: String,
        outcome: Result<remote_plugins::PluginPackage, String>,
        cx: &mut Context<Self>,
    ) {
        self.remote_plugins.installing = None;
        self.remote_plugins.cancel = None;
        if let Err(error) = &outcome {
            if remote_themes::is_cancelled_error(error) {
                self.remote_plugins.error = None;
                self.notice = Some(format!("원격 플러그인 설치 취소됨: {id}"));
                cx.notify();
                return;
            }
        }
        let publisher = self
            .remote_plugins
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.publisher.clone())
            .unwrap_or_default();
        let result = outcome.and_then(|package| {
            let manifest = self.core.install_user_plugin(&id, &package.files)?;
            Ok((
                manifest.id,
                manifest.name,
                manifest.version,
                manifest.kind,
                package.signed,
            ))
        });
        match result {
            Ok((plugin_id, name, version, kind, signed)) => {
                self.remote_plugins.error = None;
                self.state = self.core.state();
                let signed_label = if !signed {
                    String::new()
                } else if publisher.is_empty() {
                    " · minisign 서명 검증됨".to_string()
                } else {
                    format!(" · minisign 서명 검증됨 (게시자 {publisher} 위임 키)")
                };
                self.notice = Some(format!(
                    "원격 플러그인 설치됨: {name} v{version} ({kind}){signed_label} · 아래 로컬 카탈로그에서 켜고 끌 수 있습니다",
                ));
                eprintln!(
                    "[plugins] 설치: {plugin_id} v{version} ({kind}){}",
                    if signed { " [signed]" } else { "" }
                );
            }
            Err(error) => {
                self.remote_plugins.error = Some(error.clone());
                self.notice = Some(format!("원격 플러그인 설치 실패: {id}: {error}"));
            }
        }
        cx.notify();
    }

    /// Local catalog delete button (two-step): the first click arms
    /// `삭제 확인`, the second removes the user plugin.
    fn confirm_remove_user_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.plugin_confirm_delete.as_deref() != Some(id) {
            self.plugin_confirm_delete = Some(id.to_string());
            cx.notify();
            return;
        }
        self.plugin_confirm_delete = None;
        self.remove_user_plugin(id, cx);
    }

    /// Deletes an installed user plugin (folder + persisted state) through
    /// `AppCore::remove_user_plugin` and refreshes the local catalog.
    fn remove_user_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugin_confirm_delete = None;
        match self.core.remove_user_plugin(id) {
            Ok(()) => {
                self.state = self.core.state();
                self.remote_plugins.error = None;
                self.notice = Some(format!("사용자 플러그인 삭제됨: {id}"));
                eprintln!("[plugins] 삭제: {id}");
            }
            Err(error) => {
                self.remote_plugins.error = Some(error.clone());
                self.notice = Some(format!("플러그인 삭제 실패: {error}"));
            }
        }
        cx.notify();
    }

    fn reload_skin(&mut self, cx: &mut Context<Self>) {
        match load_skin(&self.core) {
            Ok(skin) => self.skin = Some(skin),
            Err(error) => {
                self.skin = None;
                self.notice = Some(format!("스킨 로드 실패: {error}"));
            }
        }
        self.animator_clocks.clear();
        self.knob_drag = None;
        cx.notify();
    }

    /// Cycles through `AppCore`'s skin list: Modern template, Odyssey, user skins.
    fn cycle_skin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let skins = self.state.skins.clone();
        if skins.is_empty() {
            return;
        }
        let current = skins
            .iter()
            .position(|skin| skin.id == self.state.active_skin)
            .unwrap_or(0);
        let next = skins[(current + 1) % skins.len()].clone();
        match self.core.set_skin(&next.id) {
            Ok(()) => {
                self.notice = Some(format!("스킨: {} ({})", next.name, next.id));
                self.reload_skin(cx);
                self.sync_from_state(window, cx);
            }
            Err(error) => self.notice = Some(format!("스킨 변경 실패: {error}")),
        }
        cx.notify();
    }

    /// Replaces the open editor's draft with a fresh bundle (used by opening
    /// the editor, `초안` reset, `템플릿으로 새로 만들기` and `스킨 불러오기`).
    /// Copies get a unique id/name; in-place user skins keep theirs. Selection,
    /// zoom/pan, undo/redo and inputs are reset like the web `loadBundleIntoDraft`.
    fn install_editor_bundle(&mut self, bundle: app_core::SkinBundle, as_copy: bool) {
        let mut draft = bundle.skin.clone();
        if as_copy {
            let existing_ids: Vec<String> = self
                .state
                .skins
                .iter()
                .map(|skin| skin.id.clone())
                .collect();
            let existing_names: Vec<String> = self
                .state
                .skins
                .iter()
                .map(|skin| skin.name.clone())
                .collect();
            draft.id = unique_skin_copy_id(&draft.id, &existing_ids);
            draft.name = unique_skin_copy_name(&draft.name, &existing_names);
        }
        let selected_id = draft
            .elements
            .first()
            .map(|element| element.id().to_string());
        let assets = bundle.assets.clone();
        let preview_bundle = app_core::SkinBundle {
            id: draft.id.clone(),
            skin: draft.clone(),
            assets: assets.clone(),
        };
        let selected_color = draft.theme.colors.keys().next().cloned();
        let selected_resource = draft.resources.keys().next().cloned();
        let multi_selected = selected_id.iter().cloned().collect();
        self.editor = Some(SkinEditorState {
            draft,
            selected_id,
            multi_selected,
            selected_color,
            selected_resource,
            selected_slot: None,
            assets,
            preview_skin: LoadedSkin::from_bundle(preview_bundle),
            zoom: 1.0,
            pan: [0.0, 0.0],
            undo: Vec::new(),
            redo: Vec::new(),
            input_session: EditorInputSession::default(),
            error: None,
        });
        self.editor_canvas_drag = None;
        self.editor_drop_target = None;
        self.editor_template_confirm = None;
    }

    fn open_skin_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        self.knob_tooltip = None;
        let skins: Vec<(String, bool)> = self
            .state
            .skins
            .iter()
            .map(|skin| (skin.id.clone(), skin.built_in))
            .collect();
        let (bundle_id, as_copy) = editor_skin_target(&self.state.active_skin, &skins);
        let bundle = match self.core.get_skin_bundle_for(&bundle_id) {
            Ok(Some(bundle)) => bundle,
            Ok(None) => match self.core.get_skin_bundle_for("modern") {
                Ok(Some(bundle)) => bundle,
                _ => {
                    self.notice = Some("Modern 템플릿 스킨을 찾을 수 없습니다".to_string());
                    cx.notify();
                    return;
                }
            },
            Err(error) => {
                self.notice = Some(format!("스킨 편집기 로드 실패: {error}"));
                cx.notify();
                return;
            }
        };
        self.install_editor_bundle(bundle, as_copy);
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    /// Loads any listed skin into the editor (Tauri `onOpenSelect`): `default`
    /// and embedded built-ins open as editable copies, user skins open in
    /// place; history and selection reset like `loadBundleIntoDraft`.
    fn editor_load_skin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.knob_tooltip = None;
        let skins: Vec<(String, bool)> = self
            .state
            .skins
            .iter()
            .map(|skin| (skin.id.clone(), skin.built_in))
            .collect();
        let (bundle_id, as_copy) = editor_skin_target(id, &skins);
        let outcome = self.core.get_skin_bundle_for(&bundle_id);
        match outcome {
            Ok(Some(bundle)) => {
                let loaded_name = bundle.skin.name.clone();
                self.install_editor_bundle(bundle, as_copy);
                if id == "default" {
                    if let Some(editor) = self.editor.as_mut() {
                        editor.draft.description = Some(
                            "Modern 기본 플레이어(Now Playing + Transport)를 편집 가능한 선언형 스킨으로 복사한 템플릿"
                                .to_string(),
                        );
                    }
                }
                self.notice = Some(if id == "default" {
                    "Modern 기본 스킨을 편집용 복사본(Modern Copy)으로 불러왔습니다. 편집 후 저장하면 사용자 스킨으로 저장됩니다."
                        .to_string()
                } else if as_copy {
                    "템플릿을 복사했습니다. id/이름을 바꾸고 요소를 편집한 뒤 저장하세요."
                        .to_string()
                } else {
                    format!("'{loaded_name}' 불러옴 — 편집 후 저장하면 같은 스킨이 업데이트됩니다.")
                });
                self.sync_editor_inputs(window, cx);
                cx.notify();
            }
            Ok(None) => {
                let message = format!("템플릿 스킨을 찾을 수 없습니다: {id}");
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(message.clone());
                }
                self.notice = Some(message);
                cx.notify();
            }
            Err(error) => {
                let message = format!("스킨을 불러오지 못했습니다: {error}");
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(message.clone());
                }
                self.notice = Some(message);
                cx.notify();
            }
        }
    }

    /// `템플릿으로 새로 만들기`: starts an editable copy of the Modern template
    /// (`default` maps to the hidden `modern` skin), like Tauri
    /// `openModernTemplate`.
    fn editor_new_from_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_load_skin("default", window, cx);
    }

    fn rebuild_editor_preview(&mut self) {
        if let Some(editor) = self.editor.as_mut() {
            let bundle = app_core::SkinBundle {
                id: editor.draft.id.clone(),
                skin: editor.draft.clone(),
                assets: editor.assets.clone(),
            };
            editor.preview_skin = LoadedSkin::from_bundle(bundle);
        }
    }

    fn editor_select_with_modifier(
        &mut self,
        id: String,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !multi {
            self.editor_select(id, window, cx);
            return;
        }
        if let Some(editor) = self.editor.as_mut() {
            let exists = find_element(&editor.draft.elements, &id).is_some();
            if editor.selected_id.as_deref() == Some(id.as_str()) {
                if editor.multi_selected.len() > 1 {
                    editor.multi_selected.remove(&id);
                    let next = editor.multi_selected.iter().next().cloned();
                    editor.selected_slot = next.as_deref().and_then(|next_id| {
                        find_element(&editor.draft.elements, next_id).and_then(|element| {
                            element_color_slots(element)
                                .first()
                                .map(|slot| slot.id.to_string())
                        })
                    });
                    editor.selected_id = next;
                }
            } else if editor.multi_selected.contains(&id) {
                editor.multi_selected.remove(&id);
            } else if exists {
                editor.multi_selected.insert(id);
            }
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    /// Selected element ids for multi-edit operations, reduced to top-level
    /// selections: an element nested inside another selected container is
    /// skipped because moving/duplicating/deleting the container already
    /// carries it.
    fn editor_selected_ids(&self) -> Vec<String> {
        let Some(editor) = self.editor.as_ref() else {
            return Vec::new();
        };
        let mut selected: BTreeSet<String> = editor
            .multi_selected
            .iter()
            .filter(|id| find_element(&editor.draft.elements, id).is_some())
            .cloned()
            .collect();
        if let Some(primary) = editor.selected_id.as_ref() {
            if find_element(&editor.draft.elements, primary).is_some() {
                selected.insert(primary.clone());
            }
        }
        selected_root_ids(&editor.draft.elements, &selected)
    }

    fn begin_editor_pan(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        self.editor_pan_drag = Some(EditorPanDrag {
            start_x: x,
            start_y: y,
            start_pan: editor.pan,
        });
        cx.notify();
    }

    fn update_editor_pan(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.editor_pan_drag.clone() else {
            return;
        };
        if let Some(editor) = self.editor.as_mut() {
            editor.pan = [
                (drag.start_pan[0] + (x - drag.start_x)).clamp(-40.0, 800.0),
                (drag.start_pan[1] + (y - drag.start_y)).clamp(-40.0, 600.0),
            ];
        }
        cx.notify();
    }

    fn finish_editor_pan(&mut self, cx: &mut Context<Self>) {
        self.editor_pan_drag = None;
        cx.notify();
    }

    fn reset_editor_pan(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.pan = [0.0, 0.0];
        }
        cx.notify();
    }

    fn editor_apply_resource_src(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .editor_resource_src_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('"')
            .to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(key) = editor.selected_resource.clone() else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("경로를 변경할 리소스를 먼저 선택하세요".to_string());
            }
            cx.notify();
            return;
        };
        let Some(resource) = editor.draft.resources.get(&key).cloned() else {
            return;
        };
        let old_src = resource.src.clone();
        let new_src = raw.replace('\\', "/");
        if new_src == old_src {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        if !valid_skin_asset_path(&new_src) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "리소스 경로가 올바르지 않습니다: '{new_src}' — 스킨 폴더 기준 상대 경로 (svg/png/jpg/jpeg/webp/gif/bmp)"
                ));
            }
            cx.notify();
            return;
        }
        if editor
            .draft
            .resources
            .iter()
            .any(|(other, res)| other != &key && res.src.eq_ignore_ascii_case(&new_src))
        {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("이미 다른 리소스가 사용하는 경로입니다: {new_src}"));
            }
            cx.notify();
            return;
        }
        let asset = editor
            .assets
            .get(&old_src)
            .cloned()
            .or_else(|| editor.assets.get(&new_src).cloned());
        let Some(asset) = asset else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("리소스 에셋 데이터를 찾을 수 없습니다: {old_src}"));
            }
            cx.notify();
            return;
        };
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor.assets.insert(new_src.clone(), asset);
            if let Some(resource) = editor.draft.resources.get_mut(&key) {
                resource.src = new_src.clone();
            }
            editor.error = None;
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("리소스 경로 변경: {key} {old_src} → {new_src}"));
        cx.notify();
    }

    /// Focuses a clicked skin Knob for keyboard nudging (`←`/`↓` −1%,
    /// `→`/`↑` +1%, Shift 5×; seek knobs step 2% / 10% of the duration) and
    /// remembers its rendered rect and bindings so the shared focus handle
    /// always nudges the knob that was clicked, not the last knob rendered.
    fn focus_knob(
        &mut self,
        id: &str,
        rect: [f32; 4],
        bind: &str,
        max_bind: Option<&str>,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.knob_keyboard = Some(KnobKeyboardState {
            id: id.to_string(),
            rect,
            bind: bind.to_string(),
            max_bind: max_bind.map(str::to_string),
            action: action.to_string(),
        });
        window.focus(&self.knob_focus, cx);
    }

    /// Nudges the keyboard-focused knob (see [`Self::focus_knob`]).
    fn nudge_knob_keyboard(
        &mut self,
        direction: f32,
        coarse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.knob_keyboard.clone() else {
            return;
        };
        let is_seek = state.action == "player.seek" || state.bind == "player.positionMs";
        let max_value = state
            .max_bind
            .as_deref()
            .map(|binding| {
                eval_number_binding(binding, &self.state, self.position_ms, self.duration_ms)
            })
            .unwrap_or(1.0)
            .max(0.0);
        if is_seek && max_value <= 0.0 {
            return;
        }
        let current =
            eval_number_binding(&state.bind, &self.state, self.position_ms, self.duration_ms)
                .clamp(0.0, max_value);
        let step = if is_seek {
            max_value * if coarse { 0.10 } else { 0.02 }
        } else if coarse {
            0.05
        } else {
            0.01
        };
        let next = (current + direction * step).clamp(0.0, max_value);
        self.show_knob_tooltip(
            &state.id,
            state.rect,
            is_seek,
            next,
            max_value,
            Some(Instant::now() + Duration::from_millis(850)),
        );
        if is_seek {
            let target = next.round().max(0.0) as u64;
            self.seek_preview = None;
            self.position_ms = target;
            if let Err(error) = self.core.seek(target) {
                self.notice = Some(error);
            }
            self.sync_from_state(window, cx);
        } else {
            self.apply_knob_action(&state.action, next, window, cx);
        }
        cx.notify();
    }

    fn editor_reset_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        self.editor_canvas_drag = None;
        self.editor_drop_target = None;
        self.open_skin_editor(window, cx);
    }

    fn sync_editor_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let name = editor.draft.name.clone();
        let id = editor.draft.id.clone();
        let author = editor.draft.author.clone().unwrap_or_default();
        let description = editor.draft.description.clone().unwrap_or_default();
        let (text, fallback) = match editor
            .selected_id
            .as_deref()
            .and_then(|selected| find_element(&editor.draft.elements, selected))
        {
            Some(Element::Text(item)) => (
                item.text.clone().unwrap_or_default(),
                item.fallback.clone().unwrap_or_default(),
            ),
            _ => (String::new(), String::new()),
        };
        let element_id = editor
            .selected_id
            .as_deref()
            .unwrap_or_default()
            .to_string();
        let color_selected = editor
            .selected_color
            .as_deref()
            .filter(|token| editor.draft.theme.colors.contains_key(*token))
            .map(str::to_string)
            .or_else(|| editor.draft.theme.colors.keys().next().cloned());
        let color_value = color_selected
            .as_deref()
            .and_then(|token| editor.draft.theme.colors.get(token))
            .cloned()
            .unwrap_or_default();
        let resource_selected = editor
            .selected_resource
            .as_deref()
            .filter(|key| editor.draft.resources.contains_key(*key))
            .map(str::to_string)
            .or_else(|| editor.draft.resources.keys().next().cloned());
        let resource_src_value = resource_selected
            .as_deref()
            .and_then(|key| editor.draft.resources.get(key))
            .map(|resource| resource.src.clone())
            .unwrap_or_default();
        let mut multi_selected = editor.multi_selected.clone();
        multi_selected.retain(|id| find_element(&editor.draft.elements, id).is_some());
        if let Some(selected) = editor
            .selected_id
            .as_ref()
            .filter(|id| find_element(&editor.draft.elements, id).is_some())
        {
            multi_selected.insert(selected.clone());
        }
        let color_name_value = color_selected.clone().unwrap_or_default();
        let resource_name_value = resource_selected.clone().unwrap_or_default();
        let (slot_selected, slot_value) = match editor
            .selected_id
            .as_deref()
            .and_then(|id| find_element(&editor.draft.elements, id))
        {
            Some(element) => {
                let slots = element_color_slots(element);
                let chosen = editor
                    .selected_slot
                    .as_deref()
                    .filter(|slot| slots.iter().any(|item| item.id == *slot))
                    .map(str::to_string)
                    .or_else(|| slots.first().map(|slot| slot.id.to_string()));
                let value = chosen
                    .as_deref()
                    .and_then(|slot| element_color_slot_value(element, slot))
                    .unwrap_or_default();
                (chosen, value)
            }
            None => (None, String::new()),
        };
        self.editor_syncing_inputs = true;
        self.editor_name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.editor_id_input
            .update(cx, |input, cx| input.set_value(id, window, cx));
        self.editor_author_input
            .update(cx, |input, cx| input.set_value(author, window, cx));
        self.editor_description_input
            .update(cx, |input, cx| input.set_value(description, window, cx));
        self.editor_element_id_input
            .update(cx, |input, cx| input.set_value(element_id, window, cx));
        self.editor_text_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.editor_fallback_input
            .update(cx, |input, cx| input.set_value(fallback, window, cx));
        self.editor_color_input
            .update(cx, |input, cx| input.set_value(color_value, window, cx));
        self.editor_color_name_input.update(cx, |input, cx| {
            input.set_value(color_name_value, window, cx)
        });
        self.editor_resource_name_input.update(cx, |input, cx| {
            input.set_value(resource_name_value, window, cx)
        });
        self.editor_element_color_input
            .update(cx, |input, cx| input.set_value(slot_value, window, cx));
        self.editor_resource_src_input.update(cx, |input, cx| {
            input.set_value(resource_src_value, window, cx)
        });
        self.editor_syncing_inputs = false;
        if let Some(editor) = self.editor.as_mut() {
            editor.selected_color = color_selected;
            editor.selected_resource = resource_selected;
            editor.selected_slot = slot_selected;
            editor.multi_selected = multi_selected;
        }
    }

    /// Updates the optional skin `author` or `description` metadata from its
    /// inspector input: trimmed, empty clears the field to `None`, coalesced
    /// into one undo step per typing session (like the name/id inputs).
    fn editor_set_optional_meta(&mut self, value: String, author: bool, cx: &mut Context<Self>) {
        let next = optional_meta_value(&value);
        let changed = self.editor.as_ref().is_some_and(|editor| {
            if author {
                editor.draft.author != next
            } else {
                editor.draft.description != next
            }
        });
        if !changed {
            return;
        }
        self.editor_begin_input_edit(if author {
            "skin-author"
        } else {
            "skin-description"
        });
        if let Some(editor) = self.editor.as_mut() {
            if author {
                editor.draft.author = next;
            } else {
                editor.draft.description = next;
            }
            editor.error = None;
            cx.notify();
        }
    }

    fn editor_set_text_field(&mut self, value: String, is_text: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(id) = editor.selected_id.clone() else {
            return;
        };
        let next = if value.is_empty() { None } else { Some(value) };
        // Only real changes of a Text element's text/fallback are undoable.
        let changed = match find_element(&editor.draft.elements, &id) {
            Some(Element::Text(item)) => {
                if is_text {
                    item.text != next
                } else {
                    item.fallback != next
                }
            }
            _ => return,
        };
        if !changed {
            return;
        }
        let field = if is_text { "text" } else { "fallback" };
        self.editor_begin_input_edit(field);
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if let Some(Element::Text(item)) = find_element_mut(&mut editor.draft.elements, &id) {
            if is_text {
                item.text = next;
            } else {
                item.fallback = next;
            }
            editor.error = None;
            cx.notify();
        }
    }

    fn editor_set_element_id(&mut self, value: String, cx: &mut Context<Self>) {
        let old_id = {
            let Some(editor) = self.editor.as_ref() else {
                return;
            };
            let Some(old_id) = editor.selected_id.clone() else {
                return;
            };
            if value == old_id
                || !valid_element_id(&value)
                || find_element(&editor.draft.elements, &value).is_some()
                || find_element(&editor.draft.elements, &old_id).is_none()
            {
                return;
            }
            old_id
        };
        self.editor_begin_input_edit("element-id");
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if !rename_element(&mut editor.draft.elements, &old_id, &value) {
            return;
        }
        editor.selected_id = Some(value);
        editor.error = None;
        cx.notify();
    }

    /// Pushes one undo snapshot for the first change of a typing session in
    /// the Skin Maker inspector `field` (`skin-name`, `skin-id`,
    /// `element-id`, `text`, `fallback`); later keystrokes in the same field
    /// are folded into that snapshot until the session ends.
    fn editor_begin_input_edit(&mut self, field: &'static str) {
        let starts = match self.editor.as_mut() {
            Some(editor) => editor.input_session.begin(field),
            None => return,
        };
        if !starts {
            return;
        }
        // `editor_push_undo` ends the session so other edits break it; the
        // snapshot just pushed belongs to `field`, so mark it again.
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor.input_session.field = Some(field);
        }
    }

    /// Ends the typing session of `field` (input blur / Enter).
    fn editor_end_input_edit(&mut self, field: &'static str) {
        if let Some(editor) = self.editor.as_mut() {
            editor.input_session.end_field(field);
        }
    }

    fn editor_duplicate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.editor_selected_ids();
        if ids.is_empty() {
            return;
        }
        self.editor_push_undo();
        let mut new_ids: Vec<String> = Vec::new();
        if let Some(editor) = self.editor.as_mut() {
            for id in &ids {
                let parent_size = editor_parent_size(
                    &editor.draft.elements,
                    id,
                    [editor.draft.size.width, editor.draft.size.height],
                );
                if let Some(new_id) = duplicate_element(&mut editor.draft.elements, id, parent_size)
                {
                    new_ids.push(new_id);
                }
            }
            if !new_ids.is_empty() {
                editor.selected_id = new_ids.last().cloned();
                editor.multi_selected = new_ids.iter().cloned().collect();
                editor.selected_slot = editor.selected_id.as_deref().and_then(|id| {
                    find_element(&editor.draft.elements, id).and_then(|element| {
                        element_color_slots(element)
                            .first()
                            .map(|slot| slot.id.to_string())
                    })
                });
                editor.error = None;
            } else {
                editor.undo.pop();
            }
        }
        if new_ids.len() == 1 {
            self.notice = Some(format!("요소 복제: {}", new_ids[0]));
        } else if new_ids.len() > 1 {
            self.notice = Some(format!("요소 {}개 복제됨", new_ids.len()));
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    /// Moves the selected element to the skin root (`None`) or into another
    /// container (`Some(id)`), keeping its absolute position where it fits and
    /// clamping into the new parent (one undo step; Tauri `moveSelectedTo`).
    fn editor_move_to_container(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(id) = editor.selected_id.clone() else {
            return;
        };
        let mut next = editor.draft.clone();
        let outcome = move_element_to_parent(
            &mut next.elements,
            [next.size.width, next.size.height],
            &id,
            target.as_deref(),
        );
        match outcome {
            Ok(true) => {
                self.editor_push_undo();
                if let Some(editor) = self.editor.as_mut() {
                    editor.draft = next;
                    editor.multi_selected = std::iter::once(id.clone()).collect();
                    editor.selected_slot =
                        find_element(&editor.draft.elements, &id).and_then(|element| {
                            element_color_slots(element)
                                .first()
                                .map(|slot| slot.id.to_string())
                        });
                    editor.error = None;
                }
                self.rebuild_editor_preview();
                self.notice = Some(match target.as_deref() {
                    Some(container) => format!("요소 이동: {id} → 컨테이너 '{container}'"),
                    None => format!("요소 이동: {id} → 최상위 (스킨)"),
                });
                cx.notify();
            }
            Ok(false) => {}
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(error.clone());
                }
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    /// Toggles one anchor edge of the selected element (web `toggleAnchor`):
    /// normalized `[left, top, right, bottom]` order, default `left+top`
    /// (serialized omitted), one undo step and live preview rebuild.
    fn editor_toggle_anchor(&mut self, edge: AnchorEdge, cx: &mut Context<Self>) {
        let Some(element) = self.editor_selected() else {
            return;
        };
        let current = normalize_anchor(&anchor_ordered_edges(element.anchor()));
        let next = toggle_anchor_edge(&current, edge);
        if next == current {
            return;
        }
        self.editor_push_undo();
        if let Some(element) = self.editor_selected_mut() {
            set_element_anchor(element, next);
        }
        self.rebuild_editor_preview();
        cx.notify();
    }

    /// Toggles `Container.clip` (default true; web `setContainerClip`): turning
    /// it on clears the field (canonical default), turning it off stores
    /// `Some(false)`; one undo step.
    fn editor_toggle_container_clip(&mut self, cx: &mut Context<Self>) {
        let Some(Element::Container(container)) = self.editor_selected() else {
            return;
        };
        let next = !container.clip.unwrap_or(true);
        self.editor_push_undo();
        if let Some(Element::Container(container)) = self.editor_selected_mut() {
            container.clip = if next { None } else { Some(false) };
        }
        self.rebuild_editor_preview();
        cx.notify();
    }

    /// Steps the selected container's corner radius by ±1 px (clamped 0–500,
    /// web `setOptionalNumber(el, "radius", …)`); one undo step.
    fn editor_cycle_container_radius(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some(Element::Container(container)) = self.editor_selected() else {
            return;
        };
        let current = container.radius.unwrap_or(0.0);
        let next = (current + delta).clamp(0.0, 500.0).round();
        let changed = container.radius.is_none() && next > 0.0
            || container
                .radius
                .is_some_and(|radius| (radius.round() - next).abs() > 0.01);
        if !changed {
            return;
        }
        self.editor_push_undo();
        if let Some(Element::Container(container)) = self.editor_selected_mut() {
            container.radius = Some(next);
        }
        self.rebuild_editor_preview();
        cx.notify();
    }

    /// Toggles skin-level `responsive` (default true; off stores `false`),
    /// matching web `setResponsive`; one undo step.
    fn editor_toggle_responsive(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let next = !editor.draft.responsive;
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor.draft.responsive = next;
            editor.error = None;
        }
        cx.notify();
    }

    /// Steps the authored skin width (axis 0, 120–4000) or height (axis 1,
    /// 60–4000) by `delta` px, re-flowing top-level elements by their anchors
    /// and clamping into the new root (`setSkinSize`); one undo step.
    fn editor_cycle_skin_size(&mut self, axis: usize, delta: f32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let old = if axis == 0 {
            editor.draft.size.width
        } else {
            editor.draft.size.height
        };
        let next = next_skin_dimension(old, axis, delta);
        if (next - old).abs() < 0.01 {
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            let old_size = (editor.draft.size.width, editor.draft.size.height);
            let width = if axis == 0 {
                next
            } else {
                editor.draft.size.width
            };
            let height = if axis == 1 {
                next
            } else {
                editor.draft.size.height
            };
            resize_skin_draft(&mut editor.draft.elements, old_size, (width, height));
            editor.draft.size.width = width;
            editor.draft.size.height = height;
            editor.error = None;
        }
        self.rebuild_editor_preview();
        cx.notify();
    }

    /// Inspector `스킨 정보` section (shown with and without a selected
    /// element, like the web inspector): author/description inputs, authored
    /// width/height cycles and the responsive toggle.
    fn editor_skin_info_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let draft = &editor.draft;
        let responsive = draft.responsive;
        v_flex()
            .gap(px(6.))
            .child(
                div()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(c(p.border_soft))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(p.text))
                    .child("스킨 정보"),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("작성자"),
                    )
                    .child(
                        div()
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .child(Input::new(&self.editor_author_input).cleanable(false)),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("설명"),
                    )
                    .child(
                        div()
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .child(
                                Input::new(&self.editor_description_input).cleanable(false),
                            ),
                    ),
            )
            .child(self.editor_cycle_row(
                "너비 (px)",
                format!("{:.0} px", draft.size.width),
                "ed-skin-width",
                cx,
                |this, cx| this.editor_cycle_skin_size(0, -10.0, cx),
                |this, cx| this.editor_cycle_skin_size(0, 10.0, cx),
            ))
            .child(self.editor_cycle_row(
                "높이 (px)",
                format!("{:.0} px", draft.size.height),
                "ed-skin-height",
                cx,
                |this, cx| this.editor_cycle_skin_size(1, -10.0, cx),
                |this, cx| this.editor_cycle_skin_size(1, 10.0, cx),
            ))
            .child(self.editor_action_button(
                "ed-skin-responsive".to_string(),
                if responsive {
                    "늘리기 (responsive): 켜짐"
                } else {
                    "늘리기 (responsive): 꺼짐"
                },
                responsive,
                cx,
                |this, cx| this.editor_toggle_responsive(cx),
            ))
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(c(p.dim))
                    .child(
                        "켜짐: 스테이지 폭에 맞춰 늘리고 최상위 요소를 앵커 규칙으로 재배치합니다(저장 폭 미만으로는 줄이지 않음). 꺼짐: 저장한 크기로 고정합니다. 편집 캔버스는 항상 선언 크기입니다.",
                    ),
            )
            .into_any_element()
    }

    fn editor_zoom_step(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let current = editor.zoom;
        let mut index = 0usize;
        let mut best = f32::MAX;
        for (candidate, step) in EDITOR_ZOOM_STEPS.iter().enumerate() {
            let distance = (step - current).abs();
            if distance < best {
                best = distance;
                index = candidate;
            }
        }
        let next = (index as i32 + direction).clamp(0, EDITOR_ZOOM_STEPS.len() as i32 - 1) as usize;
        editor.zoom = EDITOR_ZOOM_STEPS[next];
        cx.notify();
    }

    fn editor_zoom_reset(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.zoom = 1.0;
            cx.notify();
        }
    }

    fn editor_replace_resource(&mut self, resource_key: &str, cx: &mut Context<Self>) {
        let raw = self
            .editor_resource_path_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('"')
            .to_string();
        if raw.is_empty() {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("교체할 이미지 파일 경로를 입력하세요".to_string());
            }
            cx.notify();
            return;
        }
        let path = std::path::Path::new(&raw);
        let Some(ext) = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
        else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("파일 확장자를 찾을 수 없습니다: {raw}"));
            }
            cx.notify();
            return;
        };
        if !matches!(
            ext.as_str(),
            "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
        ) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "지원하지 않는 이미지 형식 '.{ext}' (svg/png/jpg/jpeg/webp/gif/bmp)"
                ));
            }
            cx.notify();
            return;
        }
        let bytes = match fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            Ok(_) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!("빈 파일입니다: {raw}"));
                }
                cx.notify();
                return;
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!("이미지 파일을 읽을 수 없습니다: {error}"));
                }
                cx.notify();
                return;
            }
        };
        let Some(old_src) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.draft.resources.get(resource_key))
            .map(|resource| resource.src.clone())
        else {
            return;
        };
        let new_src = replacement_asset_src(&old_src, &ext);
        let data_url = skin_core::data_url(&new_src, &bytes);
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            if let Some(resource) = editor.draft.resources.get_mut(resource_key) {
                resource.src = new_src.clone();
            }
            editor.assets.insert(new_src.clone(), data_url);
            editor.error = None;
        }
        self.rebuild_editor_preview();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&raw)
            .to_string();
        self.notice = Some(format!(
            "리소스 교체: {resource_key} → {file_name} ({new_src})"
        ));
        cx.notify();
    }

    /// Saves the selected `Container` element as a user template
    /// (`AppCore::save_custom_template`, persisted in `customTemplates`).
    fn editor_save_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .editor_template_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let outcome = (|| -> Result<Vec<app_core::CustomTemplate>, String> {
            let Some(selected_id) = editor.selected_id.as_ref() else {
                return Err("컨테이너(Container) 요소만 템플릿으로 저장할 수 있습니다".to_string());
            };
            let Some(element) = find_element(&editor.draft.elements, selected_id) else {
                return Err("컨테이너(Container) 요소만 템플릿으로 저장할 수 있습니다".to_string());
            };
            if !matches!(element, Element::Container(_)) {
                return Err("컨테이너(Container) 요소만 템플릿으로 저장할 수 있습니다".to_string());
            }
            let value = serde_json::to_value(element).map_err(|error| error.to_string())?;
            self.core.save_custom_template(&name, &value)
        })();
        match outcome {
            Ok(list) => {
                self.state.custom_templates = list;
                self.editor_template_confirm = None;
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = None;
                }
                self.notice = Some(format!(
                    "사용자 템플릿 '{name}' 저장됨 — 템플릿 목록에서 다른 컨테이너에 삽입할 수 있습니다"
                ));
                self.editor_template_name_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(error.clone());
                }
                self.notice = Some(error);
            }
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    /// Inserts a saved custom template (fresh ids, remapped theme tokens,
    /// centered in the selected container / its parent / the root and scaled
    /// down when the parent is smaller) as one undoable edit.
    fn editor_insert_template(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(template) = self
            .state
            .custom_templates
            .iter()
            .find(|item| item.name == name)
            .cloned()
        else {
            self.notice = Some(format!("사용자 템플릿을 찾을 수 없습니다: {name}"));
            cx.notify();
            return;
        };
        if self.editor.is_none() {
            return;
        }
        self.editor_push_undo();
        let selected = self
            .editor
            .as_ref()
            .and_then(|editor| editor.selected_id.clone());
        let mut inserted = None;
        let mut failure = None;
        if let Some(editor) = self.editor.as_mut() {
            match insert_custom_template(&mut editor.draft, &template, selected.as_deref()) {
                Ok(new_id) => {
                    editor.selected_id = Some(new_id.clone());
                    editor.multi_selected.clear();
                    editor.multi_selected.insert(new_id.clone());
                    editor.selected_slot =
                        find_element(&editor.draft.elements, &new_id).and_then(|element| {
                            element_color_slots(element)
                                .first()
                                .map(|slot| slot.id.to_string())
                        });
                    editor.error = None;
                    inserted = Some(new_id);
                }
                Err(error) => {
                    editor.undo.pop();
                    editor.error = Some(error.clone());
                    failure = Some(error);
                }
            }
        }
        if let Some(new_id) = inserted {
            self.notice = Some(format!("템플릿 삽입: {name} → {new_id}"));
        } else if let Some(error) = failure {
            self.notice = Some(error);
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    /// Two-step delete of a user template (`AppCore::delete_custom_template`):
    /// the first click arms the button, the second removes the template.
    fn editor_delete_template(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.editor_template_confirm.as_deref() != Some(name) {
            self.editor_template_confirm = Some(name.to_string());
            self.notice = Some(format!(
                "템플릿 삭제 확인: '{name}' — 삭제 버튼을 한 번 더 클릭하세요"
            ));
            cx.notify();
            return;
        }
        self.editor_template_confirm = None;
        match self.core.delete_custom_template(name) {
            Ok(list) => {
                self.state.custom_templates = list;
                self.notice = Some(format!("사용자 템플릿 삭제: {name}"));
            }
            Err(error) => self.notice = Some(format!("템플릿 삭제 실패: {error}")),
        }
        cx.notify();
    }

    fn editor_add_element(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let prefix = match kind {
            "Text" => "text",
            "Image" => "image",
            "Button" => "button",
            "Container" => "container",
            _ => "element",
        };
        let id = unique_element_id(&editor.draft.elements, prefix);
        let Some(element) = create_default_element(kind, id.clone(), &editor.draft) else {
            self.notice = Some(format!("{kind} 요소를 추가할 리소스가 없습니다"));
            cx.notify();
            return;
        };
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            let parent_id = editor.selected_id.clone();
            let mut inserted = false;
            if let Some(parent_id) = parent_id {
                if let Some(Element::Container(container)) =
                    find_element_mut(&mut editor.draft.elements, &parent_id)
                {
                    let rect = element.rect();
                    let width = rect[2].min(container.rect[2]).max(4.0);
                    let height = rect[3].min(container.rect[3]).max(4.0);
                    let x = 8.0_f32.min((container.rect[2] - width).max(0.0));
                    let y = 8.0_f32.min((container.rect[3] - height).max(0.0));
                    let mut child = element.clone();
                    child.set_rect([x, y, width, height]);
                    container.children.push(child);
                    inserted = true;
                }
            }
            if !inserted {
                editor.draft.elements.push(element);
            }
            editor.selected_id = Some(id);
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.editor_selected_ids();
        if ids.is_empty() {
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            for id in &ids {
                remove_element(&mut editor.draft.elements, id);
            }
            editor.multi_selected.clear();
            editor.selected_id = None;
            editor.selected_slot = None;
            editor.error = None;
        }
        self.editor_canvas_drag = None;
        self.editor_drop_target = None;
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_move_layer(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(id) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.selected_id.clone())
        else {
            return;
        };
        self.editor_push_undo();
        let moved = self
            .editor
            .as_mut()
            .is_some_and(|editor| move_element_in_z(&mut editor.draft.elements, &id, delta));
        if !moved {
            if let Some(editor) = self.editor.as_mut() {
                editor.undo.pop();
            }
        }
        cx.notify();
    }

    fn editor_cycle_image_color(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let tokens: Vec<&str> = editor
            .draft
            .theme
            .colors
            .keys()
            .map(String::as_str)
            .collect();
        let Some(Element::Image(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = cycle_name(&tokens, item.color.as_deref(), direction, None).map(str::to_string);
        self.editor_push_undo();
        if let Some(Element::Image(item)) = self.editor_selected_mut() {
            item.color = next;
        }
        cx.notify();
    }

    fn begin_editor_drag(
        &mut self,
        id: String,
        mode: EditorDragMode,
        x: f32,
        y: f32,
        start_rect: [f32; 4],
        parent_size: [f32; 2],
        zoom: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        if find_element(&editor.draft.elements, &id).is_none() {
            return;
        }
        // Multi-select group drag: move every other top-level selected element
        // by the same delta. Selected ancestors/descendants of the grabbed
        // element are skipped so nothing is moved twice.
        let others: Vec<(String, [f32; 4], [f32; 2])> = if mode == EditorDragMode::Move {
            let mut grabbed_ids = Vec::new();
            if let Some(element) = find_element(&editor.draft.elements, &id) {
                collect_element_ids(std::slice::from_ref(element), &mut grabbed_ids);
            }
            let grabbed_ancestors = element_ancestor_ids(&editor.draft.elements, &id);
            self.editor_selected_ids()
                .into_iter()
                .filter(|other| other != &id)
                .filter(|other| !grabbed_ids.contains(other) && !grabbed_ancestors.contains(other))
                .filter_map(|other| {
                    let rect = find_element(&editor.draft.elements, &other)?.rect();
                    let parent = editor_parent_size(
                        &editor.draft.elements,
                        &other,
                        [editor.draft.size.width, editor.draft.size.height],
                    );
                    Some((other, rect, parent))
                })
                .collect()
        } else {
            Vec::new()
        };
        let children_snapshot = if mode == EditorDragMode::Resize {
            match find_element(&editor.draft.elements, &id) {
                Some(Element::Container(container)) => Some(container.children.clone()),
                _ => None,
            }
        } else {
            None
        };
        self.editor_push_undo();
        self.editor_canvas_drag = Some(EditorCanvasDrag {
            id,
            mode,
            start_x: x,
            start_y: y,
            start_rect,
            parent_size,
            zoom,
            others,
            children_snapshot,
        });
        cx.notify();
    }

    fn update_editor_drag(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.editor_canvas_drag.clone() else {
            return;
        };
        let zoom = drag.zoom.max(0.1);
        let dx = (x - drag.start_x) / zoom;
        let dy = (y - drag.start_y) / zoom;
        let mut rect = drag.start_rect;
        match drag.mode {
            EditorDragMode::Move => {
                rect[0] = (drag.start_rect[0] + dx)
                    .round()
                    .clamp(0.0, (drag.parent_size[0] - rect[2]).max(0.0));
                rect[1] = (drag.start_rect[1] + dy)
                    .round()
                    .clamp(0.0, (drag.parent_size[1] - rect[3]).max(0.0));
            }
            EditorDragMode::Resize => {
                rect[2] = (drag.start_rect[2] + dx)
                    .round()
                    .clamp(4.0, (drag.parent_size[0] - drag.start_rect[0]).max(4.0));
                rect[3] = (drag.start_rect[3] + dy)
                    .round()
                    .clamp(4.0, (drag.parent_size[1] - drag.start_rect[1]).max(4.0));
            }
        }
        // Single-element move drags hit-test every other container under the
        // pointer (skin coordinates derived from the prepainted canvas bounds
        // and zoom); multi-element drags never reparent.
        let drop_target = if drag.mode == EditorDragMode::Move && drag.others.is_empty() {
            self.editor_canvas_bounds.get().and_then(|bounds| {
                let skin_x = (x - bounds[0]) / zoom;
                let skin_y = (y - bounds[1]) / zoom;
                self.editor.as_ref().and_then(|editor| {
                    find_container_drop_target(&editor.draft.elements, &drag.id, skin_x, skin_y)
                })
            })
        } else {
            None
        };
        let target_changed = self.editor_drop_target != drop_target;
        if target_changed {
            self.editor_drop_target = drop_target;
        }
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let mut changed = false;
        if let Some(element) = find_element_mut(&mut editor.draft.elements, &drag.id) {
            if element.rect() != rect {
                element.set_rect(rect);
                changed = true;
            }
            if let Some(snapshot) = drag.children_snapshot.as_ref() {
                if let Element::Container(container) = element {
                    // Restore from the drag-start snapshot, then re-flow anchors
                    // from the authored size to the new size, then clamp.
                    container.children = snapshot.clone();
                    skin_core::layout::resize_children(
                        &mut container.children,
                        (drag.start_rect[2], drag.start_rect[3]),
                        (rect[2], rect[3]),
                    );
                    clamp_children_to_bounds(&mut container.children, rect[2], rect[3]);
                    changed = true;
                }
            }
        }
        for (other_id, other_start, other_parent) in &drag.others {
            let mut other_rect = *other_start;
            other_rect[0] = (other_start[0] + dx)
                .round()
                .clamp(0.0, (other_parent[0] - other_rect[2]).max(0.0));
            other_rect[1] = (other_start[1] + dy)
                .round()
                .clamp(0.0, (other_parent[1] - other_rect[3]).max(0.0));
            if let Some(element) = find_element_mut(&mut editor.draft.elements, other_id) {
                if element.rect() != other_rect {
                    element.set_rect(other_rect);
                    changed = true;
                }
            }
        }
        if !changed {
            if target_changed {
                cx.notify();
            }
            return;
        }
        editor.error = None;
        cx.notify();
    }

    /// Ends a Skin Maker canvas drag. A move drag dropped over a highlighted
    /// container reparents the element through `move_element_to_parent`
    /// without pushing another undo snapshot, so the single snapshot recorded
    /// at drag start restores the original parent and position (Tauri
    /// `endInteraction`).
    fn finish_editor_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.editor_canvas_drag.take() else {
            self.editor_drop_target = None;
            return;
        };
        let target = self.editor_drop_target.take();
        let mut moved = false;
        if drag.mode == EditorDragMode::Move && drag.others.is_empty() {
            if let Some(target_id) = target.as_deref() {
                if let Some(editor) = self.editor.as_mut() {
                    match move_element_to_parent(
                        &mut editor.draft.elements,
                        [editor.draft.size.width, editor.draft.size.height],
                        &drag.id,
                        Some(target_id),
                    ) {
                        Ok(changed) => moved = changed,
                        Err(error) => editor.error = Some(error),
                    }
                }
            }
        }
        if moved {
            self.rebuild_editor_preview();
            self.sync_editor_inputs(window, cx);
            if let Some(target_id) = target.as_deref() {
                self.notice = Some(format!("요소 이동: {} → 컨테이너 '{}'", drag.id, target_id));
            }
        }
        cx.notify();
    }

    fn editor_push_undo(&mut self) {
        if let Some(editor) = &mut self.editor {
            let snapshot = editor.draft.clone();
            editor.undo.push(snapshot);
            if editor.undo.len() > 50 {
                editor.undo.remove(0);
            }
            editor.redo.clear();
            editor.input_session.end();
            editor.error = None;
        }
    }

    fn editor_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.input_session.end();
            if let Some(previous) = editor.undo.pop() {
                let current = std::mem::replace(&mut editor.draft, previous);
                editor.redo.push(current);
                if editor
                    .selected_id
                    .as_deref()
                    .is_some_and(|id| find_element(&editor.draft.elements, id).is_none())
                {
                    editor.selected_id = None;
                }
                editor.error = None;
            }
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.input_session.end();
            if let Some(next) = editor.redo.pop() {
                let current = std::mem::replace(&mut editor.draft, next);
                editor.undo.push(current);
                if editor
                    .selected_id
                    .as_deref()
                    .is_some_and(|id| find_element(&editor.draft.elements, id).is_none())
                {
                    editor.selected_id = None;
                }
                editor.error = None;
            }
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_select(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.input_session.end();
            editor.selected_slot = find_element(&editor.draft.elements, &id).and_then(|element| {
                element_color_slots(element)
                    .first()
                    .map(|slot| slot.id.to_string())
            });
            editor.multi_selected.clear();
            editor.multi_selected.insert(id.clone());
            editor.selected_id = Some(id);
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_selected(&self) -> Option<&Element> {
        let editor = self.editor.as_ref()?;
        let id = editor.selected_id.as_deref()?;
        find_element(&editor.draft.elements, id)
    }

    fn editor_selected_mut(&mut self) -> Option<&mut Element> {
        let editor = self.editor.as_mut()?;
        let id = editor.selected_id.clone()?;
        find_element_mut(&mut editor.draft.elements, &id)
    }

    fn editor_nudge(&mut self, axis: usize, delta: f32, cx: &mut Context<Self>) {
        let ids = self.editor_selected_ids();
        if ids.is_empty() {
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            for id in &ids {
                if let Some(element) = find_element_mut(&mut editor.draft.elements, id) {
                    let mut rect = element.rect();
                    let minimum = if axis >= 2 { 4.0 } else { -2000.0 };
                    rect[axis] = (rect[axis] + delta).clamp(minimum, 4000.0);
                    element.set_rect(rect);
                }
            }
        }
        cx.notify();
    }

    fn editor_cycle_text_bind(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let names: Vec<&str> = skin_core::bindings::TEXT_BINDINGS
            .iter()
            .map(|binding| binding.name)
            .collect();
        let next = cycle_name(&names, item.bind.as_deref(), direction, None).map(str::to_string);
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            item.bind = next;
        }
        cx.notify();
    }

    fn editor_cycle_font_token(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let tokens: Vec<&str> = editor
            .draft
            .theme
            .fonts
            .keys()
            .map(String::as_str)
            .collect();
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = cycle_name(
            &tokens,
            item.style.as_ref().and_then(|s| s.font.as_deref()),
            direction,
            None,
        )
        .map(str::to_string);
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            let style = item.style.get_or_insert_with(Default::default);
            style.font = next;
        }
        cx.notify();
    }

    fn editor_cycle_text_color(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let tokens: Vec<&str> = editor
            .draft
            .theme
            .colors
            .keys()
            .map(String::as_str)
            .collect();
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = cycle_name(
            &tokens,
            item.style.as_ref().and_then(|s| s.color.as_deref()),
            direction,
            None,
        )
        .map(str::to_string);
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            let style = item.style.get_or_insert_with(Default::default);
            style.color = next;
        }
        cx.notify();
    }

    fn editor_cycle_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let token_size = item
            .style
            .as_ref()
            .and_then(|style| style.font.as_deref())
            .and_then(|token| editor.draft.theme.fonts.get(token))
            .map(|raw| parse_font(Some(raw)).size)
            .unwrap_or(13.0);
        let current = item
            .style
            .as_ref()
            .and_then(|style| style.font_size)
            .unwrap_or(token_size);
        let next = ((current + delta).clamp(4.0, 200.0) * 2.0).round() / 2.0;
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            let style = item.style.get_or_insert_with(Default::default);
            if (next - token_size).abs() < 0.01 {
                style.font_size = None;
            } else {
                style.font_size = Some(next);
            }
        }
        cx.notify();
    }

    fn editor_cycle_align(&mut self, cx: &mut Context<Self>) {
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = match item.style.as_ref().and_then(|style| style.align) {
            None | Some(skin_core::TextAlign::Left) => skin_core::TextAlign::Center,
            Some(skin_core::TextAlign::Center) => skin_core::TextAlign::Right,
            Some(skin_core::TextAlign::Right) => skin_core::TextAlign::Left,
        };
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            let style = item.style.get_or_insert_with(Default::default);
            style.align = Some(next);
        }
        cx.notify();
    }

    fn editor_toggle_uppercase(&mut self, cx: &mut Context<Self>) {
        let Some(Element::Text(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = !item
            .style
            .as_ref()
            .and_then(|style| style.uppercase)
            .unwrap_or(false);
        self.editor_push_undo();
        if let Some(Element::Text(item)) = self.editor_selected_mut() {
            let style = item.style.get_or_insert_with(Default::default);
            if next {
                style.uppercase = Some(true);
            } else {
                style.uppercase = None;
            }
        }
        cx.notify();
    }

    fn editor_cycle_button_action(&mut self, direction: i32, cx: &mut Context<Self>) {
        let names: Vec<&str> = skin_core::bindings::ACTIONS
            .iter()
            .filter(|action| action.kind == "button")
            .map(|action| action.name)
            .collect();
        let Some(Element::Button(item)) = self.editor_selected().cloned() else {
            return;
        };
        let next = cycle_name(&names, Some(item.action.as_str()), direction, None);
        self.editor_push_undo();
        if let Some(Element::Button(item)) = self.editor_selected_mut() {
            if let Some(action) = next {
                item.action = action.to_string();
            }
        }
        cx.notify();
    }

    fn editor_cycle_resource(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let keys: Vec<&str> = editor.draft.resources.keys().map(String::as_str).collect();
        if keys.is_empty() {
            return;
        }
        let selected = self.editor_selected().cloned();
        let current: Option<&str> = match &selected {
            Some(Element::Button(item)) => Some(item.resource.as_str()),
            Some(Element::Image(item)) => item.resource.as_deref(),
            _ => return,
        };
        let next = cycle_name(&keys, current, direction, None).map(str::to_string);
        self.editor_push_undo();
        if let Some(element) = self.editor_selected_mut() {
            match element {
                Element::Button(item) => {
                    if let Some(key) = next {
                        item.resource = key;
                    }
                }
                Element::Image(item) => item.resource = next,
                _ => {}
            }
        }
        cx.notify();
    }

    fn editor_select_color(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            if editor.draft.theme.colors.contains_key(&name) {
                editor.selected_color = Some(name);
                editor.error = None;
            }
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_apply_color_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor_color_input.read(cx).value().trim().to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(token) = editor.selected_color.clone() else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error =
                    Some("먼저 편집할 색상 토큰을 선택하거나 + 색상으로 추가하세요".to_string());
            }
            cx.notify();
            return;
        };
        if !valid_skin_color(&value) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "색상 값이 올바르지 않습니다: '{value}' — #rgb, #rrggbb, #rrggbbaa, rgb(), rgba()"
                ));
            }
            cx.notify();
            return;
        }
        if editor.draft.theme.colors.get(&token).map(String::as_str) == Some(value.as_str()) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor
                .draft
                .theme
                .colors
                .insert(token.clone(), value.clone());
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("테마 색상 변경: {token} = {value}"));
        cx.notify();
    }

    fn editor_add_color_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let name = next_color_token_name(&editor.draft.theme.colors);
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor
                .draft
                .theme
                .colors
                .insert(name.clone(), "#ffa42b".to_string());
            editor.selected_color = Some(name.clone());
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("테마 색상 추가: {name}"));
        cx.notify();
    }

    fn editor_delete_color_token(
        &mut self,
        token: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        if !editor.draft.theme.colors.contains_key(token) {
            return;
        }
        let usage = color_token_usage_count(&editor.draft.elements, token);
        if usage > 0 {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "'{token}' 색상은 요소 {usage}개에서 사용 중이라 삭제할 수 없습니다"
                ));
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor.draft.theme.colors.remove(token);
            if editor.selected_color.as_deref() == Some(token) {
                editor.selected_color = None;
            }
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("테마 색상 삭제: {token}"));
        cx.notify();
    }

    fn editor_theme_colors_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let draft = &editor.draft;
        let selected = editor.selected_color.clone();
        let tokens: Vec<(String, String)> = draft
            .theme
            .colors
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let mut chips: Vec<AnyElement> = Vec::new();
        for (name, _) in &tokens {
            let active = selected.as_deref() == Some(name.as_str());
            let swatch = resolve_color(draft, Some(name.as_str()), c(p.panel_alt));
            let name_click = name.clone();
            chips.push(
                h_flex()
                    .id(SharedString::from(format!("ed-color-token-{name}")))
                    .gap(px(4.))
                    .items_center()
                    .px(px(5.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(if active { c(p.border) } else { c(p.panel_alt) })
                    .border_1()
                    .border_color(if active {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.editor_select_color(name_click.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .size(px(10.))
                            .flex_none()
                            .rounded(px(3.))
                            .bg(swatch)
                            .border_1()
                            .border_color(c(p.border)),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(if active { c(p.text) } else { c(p.muted) })
                            .child(name.clone()),
                    )
                    .into_any_element(),
            );
        }
        let editor_row: AnyElement = match selected.as_deref().and_then(|name| {
            draft
                .theme
                .colors
                .get(name)
                .map(|value| (name.to_string(), value.clone()))
        }) {
            Some((token, value)) => {
                let usage = color_token_usage_count(&draft.elements, &token);
                let preview = parse_css_color(&value).unwrap_or(c(p.panel_alt));
                let token_delete = token.clone();
                v_flex()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .size(px(22.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .bg(preview)
                                    .border_1()
                                    .border_color(c(p.border)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child(token.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child(if usage > 0 {
                                format!("{token} · 요소 {usage}개에서 사용 중")
                            } else {
                                format!("{token} · 사용 중인 요소 없음 (삭제 가능)")
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .rounded(px(7.))
                                    .bg(c(p.panel_alt))
                                    .border_1()
                                    .border_color(c(p.border_soft))
                                    .child(
                                        Input::new(&self.editor_color_name_input).cleanable(false),
                                    ),
                            )
                            .child(self.editor_action_button_window(
                                "ed-color-rename".to_string(),
                                "이름",
                                false,
                                cx,
                                |this, window, cx| this.editor_rename_color_token(window, cx),
                            )),
                    )
                    .child(
                        div()
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .border_1()
                            .border_color(c(p.border_soft))
                            .child(Input::new(&self.editor_color_input).cleanable(true)),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .child(self.editor_action_button_window(
                                "ed-color-apply".to_string(),
                                "색상 적용",
                                true,
                                cx,
                                |this, window, cx| this.editor_apply_color_token(window, cx),
                            ))
                            .child(self.editor_action_button_window(
                                "ed-color-delete".to_string(),
                                "색상 삭제",
                                false,
                                cx,
                                move |this, window, cx| {
                                    this.editor_delete_color_token(&token_delete, window, cx)
                                },
                            )),
                    )
                    .into_any_element()
            }
            None => div()
                .text_size(px(10.))
                .text_color(c(p.dim))
                .child("색상 토큰을 선택하거나 + 색상으로 새 토큰을 추가하세요.")
                .into_any_element(),
        };
        v_flex()
            .w_full()
            .gap(px(6.))
            .pt(px(8.))
            .border_t_1()
            .border_color(c(p.border_soft))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("테마 색상"),
                    )
                    .child(div().flex_1())
                    .child(self.editor_action_button_window(
                        "ed-color-add".to_string(),
                        "+ 색상",
                        false,
                        cx,
                        |this, window, cx| this.editor_add_color_token(window, cx),
                    )),
            )
            .child(editor_row)
            .when(!chips.is_empty(), |el| {
                el.child(
                    div()
                        .id("editor-color-list")
                        .w_full()
                        .max_h(px(150.))
                        .overflow_y_scroll()
                        .child(h_flex().flex_wrap().gap(px(4.)).children(chips)),
                )
            })
            .into_any_element()
    }

    fn editor_select_resource(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            if editor.draft.resources.contains_key(&name) {
                editor.selected_resource = Some(name);
                editor.error = None;
            }
        }
        cx.notify();
    }

    fn editor_add_resource(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .editor_new_resource_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('"')
            .to_string();
        if raw.is_empty() {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("추가할 이미지 파일 경로를 입력하세요".to_string());
            }
            cx.notify();
            return;
        }
        let path = std::path::Path::new(&raw);
        let Some(ext) = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
        else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("파일 확장자를 찾을 수 없습니다: {raw}"));
            }
            cx.notify();
            return;
        };
        if !matches!(
            ext.as_str(),
            "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
        ) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "지원하지 않는 이미지 형식 '.{ext}' (svg/png/jpg/jpeg/webp/gif/bmp)"
                ));
            }
            cx.notify();
            return;
        }
        let bytes = match fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            Ok(_) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!("빈 파일입니다: {raw}"));
                }
                cx.notify();
                return;
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!("이미지 파일을 읽을 수 없습니다: {error}"));
                }
                cx.notify();
                return;
            }
        };
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("resource");
        let base = resource_key_slug(stem);
        let key = unique_resource_key(&editor.draft.resources, &base);
        let src = format!("assets/{key}.{ext}");
        let data_url = skin_core::data_url(&src, &bytes);
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor
                .draft
                .resources
                .insert(key.clone(), skin_core::Resource { src: src.clone() });
            editor.assets.insert(src.clone(), data_url);
            editor.selected_resource = Some(key.clone());
            editor.error = None;
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&raw)
            .to_string();
        self.notice = Some(format!("리소스 추가: {key} ← {file_name} ({src})"));
        cx.notify();
    }

    fn editor_delete_resource(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        if !editor.draft.resources.contains_key(key) {
            return;
        }
        let usage = resource_usage_count(&editor.draft.elements, key);
        if usage > 0 {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "'{key}' 리소스는 요소 {usage}개에서 사용 중이라 삭제할 수 없습니다"
                ));
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            editor.draft.resources.remove(key);
            if editor.selected_resource.as_deref() == Some(key) {
                editor.selected_resource = None;
            }
            editor.error = None;
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("리소스 삭제: {key}"));
        cx.notify();
    }

    fn editor_resources_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let draft = &editor.draft;
        let selected = editor.selected_resource.clone();
        let mut chips: Vec<AnyElement> = Vec::new();
        for key in draft.resources.keys() {
            let active = selected.as_deref() == Some(key.as_str());
            let usage = resource_usage_count(&draft.elements, key);
            let key_click = key.clone();
            chips.push(
                h_flex()
                    .id(SharedString::from(format!("ed-resource-{key}")))
                    .gap(px(3.))
                    .items_center()
                    .px(px(5.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(if active { c(p.border) } else { c(p.panel_alt) })
                    .border_1()
                    .border_color(if active {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.editor_select_resource(key_click.clone(), cx);
                    }))
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(if active { c(p.text) } else { c(p.muted) })
                            .child(key.clone()),
                    )
                    .when(usage > 0, |el| {
                        el.child(
                            div()
                                .font(palette_mono_font(&p))
                                .text_size(px(8.))
                                .text_color(c(p.accent))
                                .child(format!("·{usage}")),
                        )
                    })
                    .into_any_element(),
            );
        }
        let selected_info: AnyElement = match selected.as_deref().and_then(|key| {
            draft
                .resources
                .get(key)
                .map(|resource| (key.to_string(), resource.src.clone()))
        }) {
            Some((key, _src)) => {
                let usage = resource_usage_count(&draft.elements, &key);
                let key_delete = key.clone();
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(key.clone()),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .rounded(px(7.))
                                    .bg(c(p.panel_alt))
                                    .border_1()
                                    .border_color(c(p.border_soft))
                                    .child(
                                        Input::new(&self.editor_resource_src_input)
                                            .cleanable(false),
                                    ),
                            )
                            .child(self.editor_action_button_window(
                                "ed-resource-src-apply".to_string(),
                                "경로",
                                false,
                                cx,
                                |this, window, cx| this.editor_apply_resource_src(window, cx),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child(if usage > 0 {
                                format!("요소 {usage}개에서 사용 중")
                            } else {
                                "사용 중인 요소 없음 (삭제 가능)".to_string()
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .rounded(px(7.))
                                    .bg(c(p.panel_alt))
                                    .border_1()
                                    .border_color(c(p.border_soft))
                                    .child(
                                        Input::new(&self.editor_resource_name_input)
                                            .cleanable(false),
                                    ),
                            )
                            .child(self.editor_action_button_window(
                                "ed-resource-rename".to_string(),
                                "이름",
                                false,
                                cx,
                                |this, window, cx| this.editor_rename_resource(window, cx),
                            )),
                    )
                    .child(self.editor_action_button_window(
                        "ed-resource-delete".to_string(),
                        "리소스 삭제",
                        false,
                        cx,
                        move |this, window, cx| {
                            this.editor_delete_resource(&key_delete, window, cx)
                        },
                    ))
                    .into_any_element()
            }
            None => div()
                .text_size(px(10.))
                .text_color(c(p.dim))
                .child("리소스를 선택하거나 아래에서 새 이미지를 추가하세요.")
                .into_any_element(),
        };
        let chips_box: AnyElement = if chips.is_empty() {
            div()
                .text_size(px(9.5))
                .text_color(c(p.dim))
                .child("등록된 리소스가 없습니다.")
                .into_any_element()
        } else {
            div()
                .id("editor-resource-list")
                .w_full()
                .max_h(px(110.))
                .overflow_y_scroll()
                .child(h_flex().flex_wrap().gap(px(4.)).children(chips))
                .into_any_element()
        };
        v_flex()
            .w_full()
            .gap(px(6.))
            .pt(px(8.))
            .border_t_1()
            .border_color(c(p.border_soft))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(p.text))
                    .child("리소스"),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .border_1()
                            .border_color(c(p.border_soft))
                            .child(Input::new(&self.editor_new_resource_input).cleanable(true)),
                    )
                    .child(self.editor_action_button_window(
                        "ed-resource-browse-add".to_string(),
                        "파일 선택…",
                        false,
                        cx,
                        |this, window, cx| this.editor_browse_resource_add(window, cx),
                    ))
                    .child(self.editor_action_button_window(
                        "ed-resource-add".to_string(),
                        "추가",
                        false,
                        cx,
                        |this, window, cx| this.editor_add_resource(window, cx),
                    )),
            )
            .child(selected_info)
            .child(chips_box)
            .into_any_element()
    }

    fn editor_rename_color_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .editor_color_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(old) = editor.selected_color.clone() else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("이름을 변경할 색상 토큰을 먼저 선택하세요".to_string());
            }
            cx.notify();
            return;
        };
        if raw == old {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        if !valid_element_id(&raw) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "색상 토큰 이름이 올바르지 않습니다: '{raw}' — 소문자·숫자·- (1~64자, 앞뒤/연속 - 불가)"
                ));
            }
            cx.notify();
            return;
        }
        if editor.draft.theme.colors.contains_key(&raw) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("이미 같은 색상 토큰이 있습니다: {raw}"));
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        let mut updated = 0usize;
        if let Some(editor) = self.editor.as_mut() {
            let mut colors = std::mem::take(&mut editor.draft.theme.colors);
            let value = colors.remove(&old).unwrap_or_default();
            colors.insert(raw.clone(), value);
            editor.draft.theme.colors = colors;
            updated = rename_color_token_refs(&mut editor.draft.elements, &old, &raw);
            editor.selected_color = Some(raw.clone());
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!(
            "테마 색상 이름 변경: {old} → {raw} (요소 참조 {updated}곳)"
        ));
        cx.notify();
    }

    fn editor_rename_resource(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .editor_resource_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(old) = editor.selected_resource.clone() else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some("이름을 변경할 리소스를 먼저 선택하세요".to_string());
            }
            cx.notify();
            return;
        };
        if raw == old {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        if !valid_element_id(&raw) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "리소스 키 이름이 올바르지 않습니다: '{raw}' — 소문자·숫자·- (1~64자, 앞뒤/연속 - 불가)"
                ));
            }
            cx.notify();
            return;
        }
        if editor.draft.resources.contains_key(&raw) {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!("이미 같은 리소스 키가 있습니다: {raw}"));
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        let mut updated = 0usize;
        if let Some(editor) = self.editor.as_mut() {
            if let Some(resource) = editor.draft.resources.remove(&old) {
                editor.draft.resources.insert(raw.clone(), resource);
            }
            updated = rename_resource_refs(&mut editor.draft.elements, &old, &raw);
            editor.selected_resource = Some(raw.clone());
            editor.error = None;
        }
        self.rebuild_editor_preview();
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!(
            "리소스 이름 변경: {old} → {raw} (요소 참조 {updated}곳)"
        ));
        cx.notify();
    }

    fn editor_select_color_slot(
        &mut self,
        slot: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor.selected_slot = Some(slot);
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn editor_set_element_color(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .editor_element_color_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(id) = editor.selected_id.clone() else {
            return;
        };
        let Some(slot) = editor.selected_slot.clone() else {
            return;
        };
        let Some(normalized) = normalize_element_color(&raw, &editor.draft) else {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(format!(
                    "색상이 올바르지 않습니다: '{raw}' — 테마 토큰 이름 또는 #rgb/#rrggbb/#rrggbbaa/rgb()/rgba()"
                ));
            }
            cx.notify();
            return;
        };
        let allow_literal = matches!(
            editor
                .selected_id
                .as_deref()
                .and_then(|id| find_element(&editor.draft.elements, id)),
            Some(Element::Text(_))
        ) && slot == "color";
        let mut created_token: Option<(String, String)> = None;
        let target_value = if editor.draft.theme.colors.contains_key(&normalized) || allow_literal {
            normalized.clone()
        } else if let Some((existing, _)) = editor
            .draft
            .theme
            .colors
            .iter()
            .find(|(_, value)| value.eq_ignore_ascii_case(&normalized))
        {
            existing.clone()
        } else {
            // Only Text colors accept literals in skin JSON; other slots need a
            // theme token, so a literal color becomes a fresh color-N token in
            // the same undo step.
            let token = next_color_token_name(&editor.draft.theme.colors);
            created_token = Some((token.clone(), normalized.clone()));
            token
        };
        let current = editor
            .selected_id
            .as_deref()
            .and_then(|id| find_element(&editor.draft.elements, id))
            .and_then(|element| element_color_slot_value(element, &slot));
        if current.as_deref() == Some(target_value.as_str()) && created_token.is_none() {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            if let Some((token, value)) = &created_token {
                editor
                    .draft
                    .theme
                    .colors
                    .insert(token.clone(), value.clone());
                editor.selected_color = Some(token.clone());
            }
            if let Some(element) = find_element_mut(&mut editor.draft.elements, &id) {
                set_element_color_slot(element, &slot, Some(target_value.clone()));
            }
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(match &created_token {
            Some((token, value)) => {
                format!("요소 색상: {id}.{slot} = {token} ({value}, 새 테마 색상 자동 추가)")
            }
            None => format!("요소 색상: {id}.{slot} = {target_value}"),
        });
        cx.notify();
    }

    fn editor_reset_element_color(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Some(id) = editor.selected_id.clone() else {
            return;
        };
        let Some(slot) = editor.selected_slot.clone() else {
            return;
        };
        let current = editor
            .selected_id
            .as_deref()
            .and_then(|id| find_element(&editor.draft.elements, id))
            .and_then(|element| element_color_slot_value(element, &slot));
        if current.is_none() {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = None;
            }
            cx.notify();
            return;
        }
        self.editor_push_undo();
        if let Some(editor) = self.editor.as_mut() {
            if let Some(element) = find_element_mut(&mut editor.draft.elements, &id) {
                set_element_color_slot(element, &slot, None);
            }
            editor.error = None;
        }
        self.sync_editor_inputs(window, cx);
        self.notice = Some(format!("요소 색상 기본값: {id}.{slot}"));
        cx.notify();
    }

    fn editor_element_colors_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let Some(element) = editor
            .selected_id
            .as_deref()
            .and_then(|id| find_element(&editor.draft.elements, id))
        else {
            return div().into_any_element();
        };
        let slots = element_color_slots(element);
        if slots.is_empty() {
            return div().into_any_element();
        }
        let selected_slot = editor.selected_slot.clone();
        let mut chips: Vec<AnyElement> = Vec::new();
        for slot in &slots {
            let active = selected_slot.as_deref() == Some(slot.id);
            let value = element_color_slot_value(element, slot.id);
            let swatch = resolve_color(&editor.draft, value.as_deref(), c(p.panel_alt));
            let id_click = slot.id.to_string();
            chips.push(
                h_flex()
                    .id(SharedString::from(format!("ed-elcolor-slot-{}", slot.id)))
                    .gap(px(4.))
                    .items_center()
                    .px(px(5.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(if active { c(p.border) } else { c(p.panel_alt) })
                    .border_1()
                    .border_color(if active {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.editor_select_color_slot(id_click.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .size(px(10.))
                            .flex_none()
                            .rounded(px(3.))
                            .bg(swatch)
                            .border_1()
                            .border_color(c(p.border)),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(if active { c(p.text) } else { c(p.muted) })
                            .child(slot.label),
                    )
                    .when_some(value, |el, value| {
                        el.child(
                            div()
                                .font(palette_mono_font(&p))
                                .text_size(px(8.))
                                .text_color(c(p.dim))
                                .child(value),
                        )
                    })
                    .into_any_element(),
            );
        }
        let selected = slots
            .iter()
            .find(|slot| selected_slot.as_deref() == Some(slot.id))
            .or_else(|| slots.first())
            .copied();
        let current_label = selected
            .map(|slot| {
                let value = element_color_slot_value(element, slot.id)
                    .unwrap_or_else(|| "(기본값)".to_string());
                format!("{}: {value}", slot.label)
            })
            .unwrap_or_default();
        v_flex()
            .w_full()
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.muted))
                    .child("요소 색상 (토큰 또는 직접 색상)"),
            )
            .child(h_flex().flex_wrap().gap(px(4.)).children(chips))
            .child(
                div()
                    .truncate()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.))
                    .text_color(c(p.dim))
                    .child(current_label),
            )
            .child(
                div()
                    .rounded(px(7.))
                    .bg(c(p.panel_alt))
                    .border_1()
                    .border_color(c(p.border_soft))
                    .child(Input::new(&self.editor_element_color_input).cleanable(true)),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .child(self.editor_action_button_window(
                        "ed-elcolor-apply".to_string(),
                        "색상 적용",
                        true,
                        cx,
                        |this, window, cx| this.editor_set_element_color(window, cx),
                    ))
                    .child(self.editor_action_button_window(
                        "ed-elcolor-reset".to_string(),
                        "기본값",
                        false,
                        cx,
                        |this, window, cx| this.editor_reset_element_color(window, cx),
                    )),
            )
            .into_any_element()
    }

    fn editor_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let json = match serde_json::to_string(&editor.draft) {
            Ok(json) => json,
            Err(error) => {
                if let Some(editor) = &mut self.editor {
                    editor.error = Some(format!("스킨 JSON 변환 실패: {error}"));
                }
                cx.notify();
                return;
            }
        };
        let mut assets: HashMap<String, String> = HashMap::new();
        for resource in editor.draft.resources.values() {
            if let Some(url) = editor.assets.get(&resource.src) {
                assets.insert(resource.src.clone(), url.clone());
            }
        }
        match self.core.save_user_skin(&json, &assets) {
            Ok(saved) => {
                let id = saved.id.clone();
                let name = saved.name.clone();
                let activated = self.core.set_skin(&id);
                self.editor = None;
                self.reload_skin(cx);
                self.sync_from_state(window, cx);
                self.view = MarketView::Player;
                self.notice = Some(match activated {
                    Ok(()) => format!("스킨 저장 완료: {name} ({id}) — 활성 스킨으로 적용됨"),
                    Err(error) => format!("스킨은 저장했지만 활성화하지 못했습니다: {error}"),
                });
            }
            Err(error) => {
                if let Some(editor) = &mut self.editor {
                    editor.error = Some(format!("스킨 검증/저장 실패: {error}"));
                }
            }
        }
        cx.notify();
    }

    fn editor_action_button(
        &self,
        id: String,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut MomsoryApp, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let mut button = Button::new(SharedString::from(id)).label(label).compact();
        button = if primary {
            button.primary()
        } else {
            button.secondary()
        };
        button
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| action(this, cx)))
            .into_any_element()
    }

    fn theme_pick_cycler(
        &self,
        id: &'static str,
        label: &'static str,
        value: String,
        cx: &mut Context<Self>,
        previous: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
        next: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = *self.palette();
        h_flex()
            .gap(px(4.))
            .items_center()
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.muted))
                    .child(label),
            )
            .child(self.editor_action_button_window(format!("{id}-prev"), "◀", false, cx, previous))
            .child(
                div()
                    .w(px(128.))
                    .truncate()
                    .text_align(gpui_kit::TextAlign::Center)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.text))
                    .child(value),
            )
            .child(self.editor_action_button_window(format!("{id}-next"), "▶", false, cx, next))
            .into_any_element()
    }

    fn theme_mix_part_control(
        &self,
        part: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let current = self.theme_mix_parts.mode(part);
        let mut chips: Vec<AnyElement> = Vec::new();
        // Fonts cannot be blended: the first chip means "Base fonts" and also
        // lights up when the stored mode is Base.
        let options: Vec<(&str, MixPartMode, &str)> = if part == "fonts" {
            vec![
                ("Base", MixPartMode::Blend, "mix"),
                ("Accent", MixPartMode::Accent, "accent"),
            ]
        } else {
            vec![
                ("Mix", MixPartMode::Blend, "mix"),
                ("Base", MixPartMode::Base, "base"),
                ("Accent", MixPartMode::Accent, "accent"),
            ]
        };
        for (text, mode, key) in options {
            let active = current == mode
                || (part == "fonts" && mode == MixPartMode::Blend && current == MixPartMode::Base);
            chips.push(
                div()
                    .id(SharedString::from(format!("theme-mix-part-{part}-{key}")))
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if active { c(p.accent) } else { c(p.panel_alt) })
                    .border_1()
                    .border_color(if active {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.set_theme_mix_part(part, mode, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if active { c(p.cover_bg) } else { c(p.text) })
                            .child(text),
                    )
                    .into_any_element(),
            );
        }
        h_flex()
            .gap(px(4.))
            .items_center()
            .child(
                div()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.muted))
                    .child(label),
            )
            .children(chips)
            .into_any_element()
    }

    fn theme_mix_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let len = self.themes.len();
        if len == 0 {
            return div().into_any_element();
        }
        let base = self.themes[self.theme_mix_base.min(len - 1)];
        let accent = self.themes[self.theme_mix_accent.min(len - 1)];
        v_flex()
            .flex_none()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::Shuffle)
                            .size(px(14.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("Mix & Match"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(c(p.muted))
                            .child("두 테마를 비율대로 섞어 새 테마를 미리 입어봅니다"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("비율"),
                    )
                    .child(self.editor_action_button_window(
                        "theme-mix-ratio-dec".to_string(),
                        "−",
                        false,
                        cx,
                        |this, _window, cx| this.adjust_theme_mix_ratio(-0.1, cx),
                    ))
                    .child(
                        div()
                            .w(px(42.))
                            .text_align(gpui_kit::TextAlign::Center)
                            .font(palette_mono_font(&p))
                            .text_size(px(11.))
                            .text_color(c(p.accent))
                            .child(format!("{:.0}%", self.theme_mix_ratio * 100.0)),
                    )
                    .child(self.editor_action_button_window(
                        "theme-mix-ratio-inc".to_string(),
                        "+",
                        false,
                        cx,
                        |this, _window, cx| this.adjust_theme_mix_ratio(0.1, cx),
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .items_center()
                    .child(self.theme_pick_cycler(
                        "theme-mix-base",
                        "Base",
                        base.name.to_string(),
                        cx,
                        |this, _window, cx| this.cycle_theme_mix(-1, true, cx),
                        |this, _window, cx| this.cycle_theme_mix(1, true, cx),
                    ))
                    .child(self.theme_pick_cycler(
                        "theme-mix-accent",
                        "Accent",
                        accent.name.to_string(),
                        cx,
                        |this, _window, cx| this.cycle_theme_mix(-1, false, cx),
                        |this, _window, cx| this.cycle_theme_mix(1, false, cx),
                    ))
                    .child(self.editor_action_button_window(
                        "theme-mix-start".to_string(),
                        "Mix Try on",
                        true,
                        cx,
                        |this, _window, cx| this.start_theme_mix(cx),
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child("파츠별 소스 (Mix는 비율 적용)"),
                    )
                    .child(self.theme_mix_part_control("surfaces", "배경·표면", cx))
                    .child(self.theme_mix_part_control("text", "텍스트", cx))
                    .child(self.theme_mix_part_control("accents", "포인트", cx))
                    .child(self.theme_mix_part_control("fonts", "폰트", cx)),
            )
            .child({
                let slot_key = MIX_SLOT_KEYS[self.theme_mix_slot.min(MIX_SLOT_KEYS.len() - 1)];
                let slot_override = self.theme_mix_overrides.get(slot_key);
                let slot_current = self.theme_mix_slot_color(slot_key);
                let value_badge: AnyElement = if let Some(value) = slot_override {
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .child(
                            div()
                                .size(px(11.))
                                .rounded(px(3.))
                                .bg(c(value))
                                .border_1()
                                .border_color(c(p.border)),
                        )
                        .child(
                            div()
                                .font(palette_mono_font(&p))
                                .text_size(px(9.5))
                                .text_color(c(p.accent))
                                .child(format!("덮어씀 #{value:06x}")),
                        )
                        .into_any_element()
                } else {
                    div()
                        .font(palette_mono_font(&p))
                        .text_size(px(9.5))
                        .text_color(c(p.dim))
                        .child(
                            slot_current
                                .map(|value| format!("자동 #{value:06x}"))
                                .unwrap_or_default(),
                        )
                        .into_any_element()
                };
                h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child("단일 색상 덮어쓰기"),
                    )
                    .child(self.theme_pick_cycler(
                        "theme-mix-slot",
                        "슬롯",
                        slot_key.to_string(),
                        cx,
                        |this, window, cx| this.cycle_theme_mix_slot(-1, window, cx),
                        |this, window, cx| this.cycle_theme_mix_slot(1, window, cx),
                    ))
                    .child(
                        div()
                            .w(px(98.))
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .border_1()
                            .border_color(c(p.border_soft))
                            .child(Input::new(&self.theme_mix_color_input).cleanable(false)),
                    )
                    .child(self.editor_action_button_window(
                        "theme-mix-override-apply".to_string(),
                        "색상 적용",
                        false,
                        cx,
                        |this, window, cx| this.apply_theme_mix_override(window, cx),
                    ))
                    .child(self.editor_action_button_window(
                        "theme-mix-override-clear".to_string(),
                        "해제",
                        false,
                        cx,
                        |this, window, cx| this.clear_theme_mix_override(window, cx),
                    ))
                    .child(value_badge)
            })
            .into_any_element()
    }

    fn mix_preview_card(&self, mix: &Palette) -> AnyElement {
        let tp = *mix;
        v_flex()
            .w(px(342.))
            .rounded(px(14.))
            .bg(c(tp.panel))
            .border_1()
            .border_color(c(tp.accent))
            .overflow_hidden()
            .child(theme_preview(&tp))
            .child(
                v_flex()
                    .p(px(14.))
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(tp.text))
                                    .child(mix.name),
                            )
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(999.))
                                    .bg(c(tp.accent_alt))
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(tp.cover_bg))
                                    .child("MIX · TRY ON"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(tp.muted))
                            .child(format!("by {} · {}", mix.author, mix.mode)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(tp.text))
                            .child(mix.about),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&tp))
                            .text_size(px(9.5))
                            .text_color(c(tp.dim))
                            .child(mix.id),
                    ),
            )
            .into_any_element()
    }

    fn editor_action_button_window(
        &self,
        id: String,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let mut button = Button::new(SharedString::from(id)).label(label).compact();
        button = if primary {
            button.primary()
        } else {
            button.secondary()
        };
        button
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| action(this, window, cx)))
            .into_any_element()
    }

    fn editor_cycle_row(
        &self,
        label: &'static str,
        value: String,
        id: &str,
        cx: &mut Context<Self>,
        previous: impl Fn(&mut MomsoryApp, &mut Context<Self>) + 'static,
        next: impl Fn(&mut MomsoryApp, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = *self.palette();
        v_flex()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.muted))
                    .child(label),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .child(self.editor_action_button(
                        format!("{id}-prev"),
                        "◀",
                        false,
                        cx,
                        previous,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_align(gpui_kit::TextAlign::Center)
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(c(p.text))
                            .child(value),
                    )
                    .child(self.editor_action_button(format!("{id}-next"), "▶", false, cx, next)),
            )
            .into_any_element()
    }

    fn render_editor(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let p = *self.palette();
        let Some(editor) = self.editor.as_ref() else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(p.muted))
                        .child("편집 중인 스킨 초안이 없습니다."),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(self.editor_action_button_window(
                            "editor-open".to_string(),
                            "스킨 편집기 열기",
                            true,
                            cx,
                            |this, window, cx| this.open_skin_editor(window, cx),
                        ))
                        .child(self.editor_action_button(
                            "editor-back".to_string(),
                            "플레이어로 돌아가기",
                            false,
                            cx,
                            |this, cx| {
                                this.view = MarketView::Player;
                                cx.notify();
                            },
                        )),
                )
                .into_any_element();
        };
        let draft = &editor.draft;
        let zoom = editor.zoom;
        let preview_draft = scale_skin_preview(draft, zoom);
        let layers = flatten_editor_elements(&draft.elements);
        let selected_id = editor.selected_id.clone();
        let multi_selected = editor.multi_selected.clone();
        let selected_count = multi_selected.len();
        let drop_target = self.editor_drop_target.clone();
        let drop_chip: Option<AnyElement> = drop_target.as_ref().map(|target| {
            div()
                .absolute()
                .top(px(8.))
                .left(px(0.))
                .right(px(0.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(8.))
                        .bg(c(p.accent))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(c(p.cover_bg))
                        .child(format!("놓으면 '{target}' 컨테이너로 이동")),
                )
                .into_any_element()
        });
        let skin_cycle_row: Option<AnyElement> = if self.state.skins.is_empty() {
            None
        } else {
            let skins: Vec<(String, bool)> = self
                .state
                .skins
                .iter()
                .map(|skin| (skin.id.clone(), skin.built_in))
                .collect();
            let current_index = editor_skin_cycle_index(&editor.draft.id, &skins);
            let len = self.state.skins.len();
            let prev_id = self.state.skins[(current_index + len - 1) % len].id.clone();
            let next_id = self.state.skins[(current_index + 1) % len].id.clone();
            let label = self.state.skins[current_index].name.clone();
            Some(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("스킨 불러오기"),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .child(self.editor_action_button_window(
                                "editor-skin-prev".to_string(),
                                "◀",
                                false,
                                cx,
                                move |this, window, cx| this.editor_load_skin(&prev_id, window, cx),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_align(gpui_kit::TextAlign::Center)
                                    .font(palette_mono_font(&p))
                                    .text_size(px(10.))
                                    .text_color(c(p.text))
                                    .child(label),
                            )
                            .child(self.editor_action_button_window(
                                "editor-skin-next".to_string(),
                                "▶",
                                false,
                                cx,
                                move |this, window, cx| this.editor_load_skin(&next_id, window, cx),
                            )),
                    )
                    .into_any_element(),
            )
        };
        let layer_rows: Vec<AnyElement> = layers
            .iter()
            .enumerate()
            .map(|(index, (depth, kind, id))| {
                let primary = selected_id.as_deref() == Some(id.as_str());
                let active = primary || multi_selected.contains(id);
                let is_drop_target = drop_target.as_deref() == Some(id.as_str());
                let id_click = id.clone();
                let padding = 8.0 + *depth as f32 * 12.0;
                h_flex()
                    .id(SharedString::from(format!("editor-layer-{index}")))
                    .pl(px(padding))
                    .pr(px(8.))
                    .py(px(5.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(primary, |el| el.bg(c(p.panel_alt)))
                    .when(active && !primary, |el| el.bg(c(p.border).opacity(0.45)))
                    .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
                    .when(is_drop_target, |el| {
                        el.bg(c(p.accent).opacity(0.22))
                            .border_1()
                            .border_color(c(p.accent))
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let multi = event.modifiers().control || event.modifiers().shift;
                        this.editor_select_with_modifier(id_click.clone(), multi, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(54.))
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(8.5))
                            .text_color(c(p.accent))
                            .child(*kind),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.))
                            .text_color(if primary {
                                c(p.accent)
                            } else if active {
                                c(p.text)
                            } else {
                                c(p.muted)
                            })
                            .child(id.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        let preview_elements = self.skin_elements(&preview_draft.elements, &preview_draft, cx);
        // Secondary selected elements: thin outlines; clicking one makes it the
        // primary selection (then it can be dragged like any single element).
        let primary_id = selected_id.clone().unwrap_or_default();
        let secondary_overlays: Vec<AnyElement> = self
            .editor_selected_ids()
            .into_iter()
            .filter(|id| id != &primary_id)
            .filter_map(|id| {
                let rect = absolute_rect_for(&preview_draft.elements, &id)?;
                let select_id = id.clone();
                Some(
                    div()
                        .id(SharedString::from(format!("editor-secondary-{id}")))
                        .absolute()
                        .left(px(rect[0]))
                        .top(px(rect[1]))
                        .w(px(rect[2]))
                        .h(px(rect[3]))
                        .border_1()
                        .border_color(c(p.accent).opacity(0.65))
                        .rounded(px(3.))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.editor_select(select_id.clone(), window, cx);
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        let selection_overlay = selected_id.as_deref().and_then(|id| {
            let rect = absolute_rect_for(&preview_draft.elements, id)?;
            let start_rect = find_element(&draft.elements, id)?.rect();
            let parent_size =
                editor_parent_size(&draft.elements, id, [draft.size.width, draft.size.height]);
            let move_id = id.to_string();
            let resize_id = id.to_string();
            Some(
                div()
                    .id("editor-selection")
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .border_2()
                    .border_color(c(p.accent))
                    .rounded(px(3.))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.begin_editor_drag(
                                move_id.clone(),
                                EditorDragMode::Move,
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                start_rect,
                                parent_size,
                                zoom,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .id("editor-resize-handle")
                            .absolute()
                            .right(px(-5.))
                            .bottom(px(-5.))
                            .size(px(12.))
                            .rounded(px(3.))
                            .bg(c(p.accent))
                            .border_1()
                            .border_color(c(p.cover_bg))
                            .cursor(CursorStyle::ResizeUpDown)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                    cx.stop_propagation();
                                    this.begin_editor_drag(
                                        resize_id.clone(),
                                        EditorDragMode::Resize,
                                        event.position.x.as_f32(),
                                        event.position.y.as_f32(),
                                        start_rect,
                                        parent_size,
                                        zoom,
                                        cx,
                                    );
                                }),
                            ),
                    )
                    .into_any_element(),
            )
        });

        let undo_disabled = editor.undo.is_empty();
        let redo_disabled = editor.redo.is_empty();
        let mut undo_button = Button::new("editor-undo")
            .secondary()
            .compact()
            .icon(IconName::RotateCcw)
            .tooltip("실행 취소")
            .disabled(undo_disabled);
        if !undo_disabled {
            undo_button = undo_button.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.editor_undo(window, cx);
            }));
        }
        let mut redo_button = Button::new("editor-redo")
            .secondary()
            .compact()
            .icon(IconName::RotateCw)
            .tooltip("다시 실행")
            .disabled(redo_disabled);
        if !redo_disabled {
            redo_button = redo_button.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.editor_redo(window, cx);
            }));
        }

        let error_banner: Option<AnyElement> = editor.error.clone().map(|error| {
            div()
                .mx(px(12.))
                .mt(px(6.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(c(p.bg))
                .border_1()
                .border_color(c(p.accent_alt))
                .text_size(px(10.5))
                .text_color(c(p.text))
                .child(error)
                .into_any_element()
        });

        h_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(c(p.panel_alt))
            .child(
                v_flex()
                    .w(px(172.))
                    .h_full()
                    .flex_none()
                    .bg(c(p.panel))
                    .border_r_1()
                    .border_color(c(p.border))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .px(px(12.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(c(p.border_soft))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.accent))
                                    .child("SKIN MAKER"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child(draft.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.))
                                    .text_color(c(p.dim))
                                    .child(format!(
                                        "{} · {}요소{}",
                                        draft.id,
                                        layers.len(),
                                        if selected_count > 1 {
                                            format!(" · {selected_count}개 선택")
                                        } else {
                                            String::new()
                                        }
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(6.))
                            .items_center()
                            .border_b_1()
                            .border_color(c(p.border_soft))
                            .child(undo_button)
                            .child(redo_button)
                            .child(self.editor_action_button_window(
                                "editor-reset".to_string(),
                                "초안",
                                false,
                                cx,
                                |this, window, cx| this.editor_reset_draft(window, cx),
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(6.))
                            .border_b_1()
                            .border_color(c(p.border_soft))
                            .child(self.editor_action_button_window(
                                "editor-template-new".to_string(),
                                "템플릿으로 새로 만들기",
                                false,
                                cx,
                                |this, window, cx| this.editor_new_from_template(window, cx),
                            ))
                            .when_some(skin_cycle_row, |el, row| el.child(row)),
                    )
                    .child(
                        div()
                            .id("editor-layers-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .py(px(4.))
                            .children(layer_rows),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(7.))
                            .border_t_1()
                            .border_color(c(p.border_soft))
                            .child(
                                div()
                                    .rounded(px(6.))
                                    .bg(c(p.cover_bg))
                                    .child(Input::new(&self.editor_name_input).cleanable(false)),
                            )
                            .child(
                                div()
                                    .rounded(px(6.))
                                    .bg(c(p.cover_bg))
                                    .child(Input::new(&self.editor_id_input).cleanable(false)),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .child(self.editor_action_button_window(
                                        "editor-add-text".to_string(),
                                        "+ Text",
                                        false,
                                        cx,
                                        |this, window, cx| {
                                            this.editor_add_element("Text", window, cx)
                                        },
                                    ))
                                    .child(self.editor_action_button_window(
                                        "editor-add-image".to_string(),
                                        "+ Image",
                                        false,
                                        cx,
                                        |this, window, cx| {
                                            this.editor_add_element("Image", window, cx)
                                        },
                                    ))
                                    .child(self.editor_action_button_window(
                                        "editor-add-container".to_string(),
                                        "+ Box",
                                        false,
                                        cx,
                                        |this, window, cx| {
                                            this.editor_add_element("Container", window, cx)
                                        },
                                    ))
                                    .when(!draft.resources.is_empty(), |el| {
                                        el.child(self.editor_action_button_window(
                                            "editor-add-button".to_string(),
                                            "+ Button",
                                            false,
                                            cx,
                                            |this, window, cx| {
                                                this.editor_add_element("Button", window, cx)
                                            },
                                        ))
                                    }),
                            )
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .pt(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(p.muted))
                                            .child("템플릿 (컨테이너 저장 · 클릭해 삽입)"),
                                    )
                                    .child(
                                        div()
                                            .rounded(px(6.))
                                            .bg(c(p.cover_bg))
                                            .child(
                                                Input::new(&self.editor_template_name_input)
                                                    .cleanable(false),
                                            ),
                                    )
                                    .child(self.editor_action_button_window(
                                        "editor-template-save".to_string(),
                                        "컨테이너를 템플릿으로 저장",
                                        false,
                                        cx,
                                        |this, window, cx| this.editor_save_template(window, cx),
                                    ))
                                    .when(!self.state.custom_templates.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .id("editor-template-list")
                                                .max_h(px(110.))
                                                .overflow_y_scroll()
                                                .children(
                                                    self.state
                                                        .custom_templates
                                                        .iter()
                                                        .map(|template| {
                                                            let insert_name = template.name.clone();
                                                            let delete_name = template.name.clone();
                                                            let armed = self
                                                                .editor_template_confirm
                                                                .as_deref()
                                                                == Some(template.name.as_str());
                                                            h_flex()
                                                                .gap(px(4.))
                                                                .items_center()
                                                                .mb(px(3.))
                                                                .child(
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "editor-template-insert-{}",
                                                                                template.name
                                                                            ),
                                                                        ))
                                                                        .flex_1()
                                                                        .min_w(px(0.))
                                                                        .px(px(6.))
                                                                        .py(px(4.))
                                                                        .rounded(px(5.))
                                                                        .bg(c(p.cover_bg))
                                                                        .border_1()
                                                                        .border_color(c(
                                                                            p.border_soft,
                                                                        ))
                                                                        .cursor_pointer()
                                                                        .hover(|style| {
                                                                            style.border_color(c(
                                                                                p.accent,
                                                                            ))
                                                                        })
                                                                        .on_click(cx.listener(
                                                                            move |this,
                                                                                  _: &ClickEvent,
                                                                                  window,
                                                                                  cx| {
                                                                                this.editor_insert_template(
                                                                                    &insert_name,
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .truncate()
                                                                                .text_size(px(10.))
                                                                                .text_color(c(p.text))
                                                                                .child(
                                                                                    template
                                                                                        .name
                                                                                        .clone(),
                                                                                ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "editor-template-delete-{}",
                                                                                template.name
                                                                            ),
                                                                        ))
                                                                        .flex_none()
                                                                        .px(px(5.))
                                                                        .py(px(4.))
                                                                        .rounded(px(5.))
                                                                        .bg(c(if armed {
                                                                            p.accent_alt
                                                                        } else {
                                                                            p.cover_bg
                                                                        }))
                                                                        .border_1()
                                                                        .border_color(c(
                                                                            p.border_soft,
                                                                        ))
                                                                        .cursor_pointer()
                                                                        .on_click(cx.listener(
                                                                            move |this,
                                                                                  _: &ClickEvent,
                                                                                  _window,
                                                                                  cx| {
                                                                                this.editor_delete_template(
                                                                                    &delete_name,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .text_size(px(10.))
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(if armed {
                                                                                    c(p.cover_bg)
                                                                                } else {
                                                                                    c(p.muted)
                                                                                })
                                                                                .child(if armed {
                                                                                    "확인"
                                                                                } else {
                                                                                    "×"
                                                                                }),
                                                                        ),
                                                                )
                                                                .into_any_element()
                                                        })
                                                        .collect::<Vec<_>>(),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(c(p.dim))
                                    .child(format!(
                                        "복사본으로 저장: {} ({})",
                                        draft.name, draft.id
                                    )),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .px(px(14.))
                            .py(px(8.))
                            .bg(c(p.panel))
                            .border_b_1()
                            .border_color(c(p.border))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c(p.text))
                                            .child(format!("Skin Maker · {}", draft.name)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(c(p.muted))
                                            .child(
                                                "레이어를 선택해 인스펙터에서 수정하거나, 캔버스에서 드래그해 이동·크기 조절하세요.",
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .gap(px(2.))
                                    .items_center()
                                    .child(self.editor_action_button(
                                        "editor-zoom-out".to_string(),
                                        "−",
                                        false,
                                        cx,
                                        |this, cx| this.editor_zoom_step(-1, cx),
                                    ))
                                    .child(self.editor_action_button(
                                        "editor-zoom-reset".to_string(),
                                        format!("{:.0}%", zoom * 100.0),
                                        false,
                                        cx,
                                        |this, cx| this.editor_zoom_reset(cx),
                                    ))
                                    .child(self.editor_action_button(
                                        "editor-zoom-in".to_string(),
                                        "+",
                                        false,
                                        cx,
                                        |this, cx| this.editor_zoom_step(1, cx),
                                    ))
                                    .child(self.editor_action_button(
                                        "editor-pan-reset".to_string(),
                                        "팬",
                                        false,
                                        cx,
                                        |this, cx| this.reset_editor_pan(cx),
                                    )),
                            )
                            .child(self.editor_action_button(
                                "editor-cancel".to_string(),
                                "닫기",
                                false,
                                cx,
                                |this, cx| {
                                    this.view = MarketView::Player;
                                    cx.notify();
                                },
                            ))
                            .child(self.editor_action_button_window(
                                "editor-save".to_string(),
                                "복사본으로 저장",
                                true,
                                cx,
                                |this, window, cx| this.editor_save(window, cx),
                            )),
                    )
                    .when_some(error_banner, |el, banner| el.child(banner))
                    .child(
                        div()
                            .id("editor-canvas-scroll")
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .overflow_x_scroll()
                            .overflow_y_scroll()
                            .px(px(4.))
                            .py(px(14.))
                            .child({
                                let pan = editor.pan;
                                let base = 40.0_f32;
                                let off_x = (base + pan[0]).max(0.0);
                                let off_y = (base + pan[1]).max(0.0);
                                let canvas_w = draft.size.width * zoom;
                                let canvas_h = draft.size.height * zoom;
                                div()
                                    .on_children_prepainted({
                                        let bounds_cell = Rc::clone(&self.editor_canvas_bounds);
                                        move |bounds, _window, _cx| {
                                            if let Some(bounds) = bounds.first() {
                                                bounds_cell.set(Some([
                                                    bounds.origin.x.as_f32(),
                                                    bounds.origin.y.as_f32(),
                                                    bounds.size.width.as_f32(),
                                                    bounds.size.height.as_f32(),
                                                ]));
                                            }
                                        }
                                    })
                                    .id("editor-pan-surface")
                                    .relative()
                                    .flex_none()
                                    .w(px(canvas_w + off_x * 2.0))
                                    .h(px(canvas_h + off_y * 2.0))
                                    .on_mouse_down(
                                        MouseButton::Middle,
                                        cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                            cx.stop_propagation();
                                            this.begin_editor_pan(
                                                event.position.x.as_f32(),
                                                event.position.y.as_f32(),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(off_x))
                                            .top(px(off_y))
                                            .w(px(canvas_w))
                                            .h(px(canvas_h))
                                            .child(
                                                div()
                                                    .relative()
                                                    .size_full()
                                                    .bg(c(p.bg))
                                                    .overflow_hidden()
                                                    .children(preview_elements)
                                                    .children(secondary_overlays)
                                                    .when_some(selection_overlay, |el, overlay| {
                                                        el.child(overlay)
                                                    })
                                                    .when_some(drop_chip, |el, chip| {
                                                        el.child(chip)
                                                    }),
                                            ),
                                    )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .w(px(224.))
                    .h_full()
                    .flex_none()
                    .bg(c(p.panel))
                    .border_l_1()
                    .border_color(c(p.border))
                    .child(
                        div()
                            .flex_none()
                            .px(px(12.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(c(p.border_soft))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("선택한 요소"),
                    )
                    .child(
                        div()
                            .id("editor-inspector-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .p(px(12.))
                            .child(self.editor_inspector(cx)),
                    ),
            )
            .into_any_element()
    }

    fn editor_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(element) = self.editor_selected() else {
            return v_flex()
                .gap(px(9.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(p.muted))
                        .child("왼쪽 레이어 목록에서 요소를 선택하세요."),
                )
                .child(self.editor_theme_colors_section(cx))
                .child(self.editor_resources_section(cx))
                .child(self.editor_skin_info_section(cx))
                .into_any_element();
        };
        let kind = element_type_name(element);
        let id = element.id().to_string();
        let rect = element.rect();
        let (skin_size, parent_pill) = self
            .editor
            .as_ref()
            .map(|editor| {
                (
                    [editor.draft.size.width, editor.draft.size.height],
                    parent_container_id(&editor.draft.elements, &id),
                )
            })
            .unwrap_or(([0.0, 0.0], None));
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(c(p.panel_alt))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(c(p.accent))
                        .child(kind),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font(palette_mono_font(&p))
                        .text_size(px(10.))
                        .text_color(c(p.text))
                        .child(id.clone()),
                )
                .when_some(parent_pill.clone(), |el, parent| {
                    el.child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(c(p.panel_alt))
                            .text_size(px(9.))
                            .text_color(c(p.muted))
                            .child(format!("↳ {parent}")),
                    )
                })
                .into_any_element(),
        );
        if let Some(editor) = self.editor.as_ref() {
            if editor.multi_selected.len() > 1 {
                rows.push(
                    div()
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .bg(c(p.panel_alt))
                        .border_1()
                        .border_color(c(p.accent))
                        .text_size(px(10.))
                        .text_color(c(p.text))
                        .child(format!(
                            "{}개 요소 선택됨 · 복제/삭제/이동은 선택 전체에 적용",
                            editor.multi_selected.len()
                        ))
                        .into_any_element(),
                );
            }
        }
        rows.push(
            v_flex()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p.muted))
                        .child("요소 ID (소문자·숫자·-, 전체에서 유일)"),
                )
                .child(
                    div()
                        .rounded(px(7.))
                        .bg(c(p.panel_alt))
                        .child(Input::new(&self.editor_element_id_input).cleanable(false)),
                )
                .into_any_element(),
        );
        rows.push(
            h_flex()
                .flex_wrap()
                .gap(px(4.))
                .items_center()
                .child(self.editor_action_button(
                    "ed-layer-front".to_string(),
                    "▲ 앞으로",
                    false,
                    cx,
                    |this, cx| this.editor_move_layer(1, cx),
                ))
                .child(self.editor_action_button(
                    "ed-layer-back".to_string(),
                    "▼ 뒤로",
                    false,
                    cx,
                    |this, cx| this.editor_move_layer(-1, cx),
                ))
                .child(self.editor_action_button_window(
                    "ed-delete".to_string(),
                    "삭제",
                    false,
                    cx,
                    |this, window, cx| this.editor_delete_selected(window, cx),
                ))
                .child(self.editor_action_button_window(
                    "ed-duplicate".to_string(),
                    "복제",
                    false,
                    cx,
                    |this, window, cx| this.editor_duplicate_selected(window, cx),
                ))
                .into_any_element(),
        );

        let labels = ["X", "Y", "W", "H"];
        let mut rect_rows: Vec<AnyElement> = Vec::new();
        for (axis, label) in labels.iter().enumerate() {
            let value = rect[axis];
            let text = if (value - value.round()).abs() < 0.05 {
                format!("{:.0}", value)
            } else {
                format!("{:.1}", value)
            };
            rect_rows.push(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        div()
                            .w(px(14.))
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child(*label),
                    )
                    .child(self.editor_action_button(
                        format!("ed-rect-{axis}-minus"),
                        "−",
                        false,
                        cx,
                        move |this, cx| this.editor_nudge(axis, -1.0, cx),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_align(gpui_kit::TextAlign::Center)
                            .font(palette_mono_font(&p))
                            .text_size(px(10.5))
                            .text_color(c(p.text))
                            .child(text),
                    )
                    .child(self.editor_action_button(
                        format!("ed-rect-{axis}-plus"),
                        "+",
                        false,
                        cx,
                        move |this, cx| this.editor_nudge(axis, 1.0, cx),
                    ))
                    .into_any_element(),
            );
        }
        let parent_size = self
            .editor
            .as_ref()
            .map(|editor| editor_parent_size(&editor.draft.elements, &id, skin_size))
            .unwrap_or(skin_size);
        let fmt_dim = |value: f32| {
            if (value - value.round()).abs() < 0.05 {
                format!("{:.0}", value)
            } else {
                format!("{:.1}", value)
            }
        };
        let rect_hint = match parent_pill.as_deref() {
            Some(parent) => format!(
                "컨테이너 '{parent}' 기준 상대 좌표 ({}×{})",
                fmt_dim(parent_size[0]),
                fmt_dim(parent_size[1])
            ),
            None => format!(
                "스킨 기준 좌표 ({}×{})",
                fmt_dim(skin_size[0]),
                fmt_dim(skin_size[1])
            ),
        };
        rows.push(
            v_flex()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p.muted))
                        .child("위치 / 크기 (px)"),
                )
                .children(rect_rows)
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(c(p.dim))
                        .child(rect_hint),
                )
                .into_any_element(),
        );
        if let Some(editor) = self.editor.as_ref() {
            let mut move_targets: Vec<Option<String>> = vec![None];
            move_targets.extend(
                container_targets(&editor.draft.elements, &id)
                    .into_iter()
                    .map(|(target, _)| Some(target)),
            );
            let current_index = move_targets
                .iter()
                .position(|target| target.as_deref() == parent_pill.as_deref())
                .unwrap_or(0);
            let previous_target =
                move_targets[(current_index + move_targets.len() - 1) % move_targets.len()].clone();
            let next_target = move_targets[(current_index + 1) % move_targets.len()].clone();
            rows.push(
                self.editor_cycle_row(
                    "컨테이너로 이동",
                    parent_pill
                        .clone()
                        .unwrap_or_else(|| "최상위 (스킨)".to_string()),
                    "ed-move-container",
                    cx,
                    move |this, cx| this.editor_move_to_container(previous_target.clone(), cx),
                    move |this, cx| this.editor_move_to_container(next_target.clone(), cx),
                ),
            );
        }
        let anchor = element.anchor();
        let anchor_buttons: Vec<AnyElement> = [
            (AnchorEdge::Left, "left", "왼쪽"),
            (AnchorEdge::Top, "top", "위"),
            (AnchorEdge::Right, "right", "오른쪽"),
            (AnchorEdge::Bottom, "bottom", "아래"),
        ]
        .into_iter()
        .map(|(edge, key, label)| {
            let active = anchor.has(edge);
            div()
                .id(SharedString::from(format!("ed-anchor-{key}")))
                .flex_1()
                .py(px(4.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(c(if active { p.accent } else { p.panel_alt }))
                .border_1()
                .border_color(c(if active { p.accent } else { p.border_soft }))
                .text_size(px(10.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(c(if active { p.cover_bg } else { p.muted }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.editor_toggle_anchor(edge, cx);
                }))
                .child(label)
                .into_any_element()
        })
        .collect();
        rows.push(
            v_flex()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p.muted))
                        .child("앵커 — 부모 크기가 바뀔 때 자식 고정/늘이기 (모두 끄면 가운데)"),
                )
                .child(h_flex().gap(px(4.)).children(anchor_buttons))
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(c(p.dim))
                        .child(anchor_summary(anchor)),
                )
                .into_any_element(),
        );

        match element {
            Element::Text(item) => {
                rows.push(
                    v_flex()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("표시 텍스트 (bind가 없을 때)"),
                        )
                        .child(
                            div()
                                .rounded(px(7.))
                                .bg(c(p.panel_alt))
                                .child(Input::new(&self.editor_text_input).cleanable(true)),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("대체 텍스트 (fallback)"),
                        )
                        .child(
                            div()
                                .rounded(px(7.))
                                .bg(c(p.panel_alt))
                                .child(Input::new(&self.editor_fallback_input).cleanable(true)),
                        )
                        .into_any_element(),
                );
                let bind = item.bind.clone().unwrap_or_else(|| "(없음)".to_string());
                rows.push(self.editor_cycle_row(
                    "바인딩",
                    bind,
                    "ed-text-bind",
                    cx,
                    |this, cx| this.editor_cycle_text_bind(-1, cx),
                    |this, cx| this.editor_cycle_text_bind(1, cx),
                ));
                let font = item
                    .style
                    .as_ref()
                    .and_then(|style| style.font.clone())
                    .unwrap_or_else(|| "(기본)".to_string());
                rows.push(self.editor_cycle_row(
                    "폰트 토큰",
                    font,
                    "ed-text-font",
                    cx,
                    |this, cx| this.editor_cycle_font_token(-1, cx),
                    |this, cx| this.editor_cycle_font_token(1, cx),
                ));
                let size_text = match item.style.as_ref().and_then(|style| style.font_size) {
                    Some(size) => format!("{size}px (직접)"),
                    None => "토큰 크기".to_string(),
                };
                rows.push(self.editor_cycle_row(
                    "글자 크기",
                    size_text,
                    "ed-text-size",
                    cx,
                    |this, cx| this.editor_cycle_font_size(-1.0, cx),
                    |this, cx| this.editor_cycle_font_size(1.0, cx),
                ));
                let color = item
                    .style
                    .as_ref()
                    .and_then(|style| style.color.clone())
                    .unwrap_or_else(|| "(기본)".to_string());
                rows.push(self.editor_cycle_row(
                    "색상 토큰",
                    color,
                    "ed-text-color",
                    cx,
                    |this, cx| this.editor_cycle_text_color(-1, cx),
                    |this, cx| this.editor_cycle_text_color(1, cx),
                ));
                let align = match item.style.as_ref().and_then(|style| style.align) {
                    None | Some(skin_core::TextAlign::Left) => "left",
                    Some(skin_core::TextAlign::Center) => "center",
                    Some(skin_core::TextAlign::Right) => "right",
                };
                rows.push(self.editor_action_button(
                    "ed-text-align".to_string(),
                    format!("정렬: {align} (클릭하여 전환)"),
                    false,
                    cx,
                    |this, cx| this.editor_cycle_align(cx),
                ));
                let uppercase = item
                    .style
                    .as_ref()
                    .and_then(|style| style.uppercase)
                    .unwrap_or(false);
                rows.push(self.editor_action_button(
                    "ed-text-upper".to_string(),
                    format!("대문자: {}", if uppercase { "켜짐" } else { "꺼짐" }),
                    false,
                    cx,
                    |this, cx| this.editor_toggle_uppercase(cx),
                ));
            }
            Element::Button(item) => {
                rows.push(self.editor_cycle_row(
                    "동작",
                    item.action.clone(),
                    "ed-button-action",
                    cx,
                    |this, cx| this.editor_cycle_button_action(-1, cx),
                    |this, cx| this.editor_cycle_button_action(1, cx),
                ));
                rows.push(self.editor_cycle_row(
                    "리소스",
                    item.resource.clone(),
                    "ed-button-resource",
                    cx,
                    |this, cx| this.editor_cycle_resource(-1, cx),
                    |this, cx| this.editor_cycle_resource(1, cx),
                ));
            }
            Element::Image(item) => {
                rows.push(
                    self.editor_cycle_row(
                        "리소스",
                        item.resource
                            .clone()
                            .unwrap_or_else(|| "(단색 토큰)".to_string()),
                        "ed-image-resource",
                        cx,
                        |this, cx| this.editor_cycle_resource(-1, cx),
                        |this, cx| this.editor_cycle_resource(1, cx),
                    ),
                );
                rows.push(self.editor_cycle_row(
                    "단색 토큰",
                    item.color.clone().unwrap_or_else(|| "(없음)".to_string()),
                    "ed-image-color",
                    cx,
                    |this, cx| this.editor_cycle_image_color(-1, cx),
                    |this, cx| this.editor_cycle_image_color(1, cx),
                ));
            }
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
                rows.push(
                    div()
                        .text_size(px(10.5))
                        .text_color(c(p.muted))
                        .child(format!("바인딩: {} · 동작: {}", item.bind, item.action))
                        .into_any_element(),
                );
            }
            Element::VuMeter(item) => {
                let channels = match item.channels.unwrap_or(MeterChannels::Stereo) {
                    MeterChannels::Mono => "mono",
                    MeterChannels::Stereo => "stereo",
                };
                let orientation = match item.orientation.unwrap_or(MeterOrientation::Horizontal) {
                    MeterOrientation::Horizontal => "horizontal",
                    MeterOrientation::Vertical => "vertical",
                };
                rows.push(
                    div()
                        .text_size(px(10.5))
                        .text_color(c(p.muted))
                        .child(format!(
                            "VU 미터 · {}세그먼트 · {channels} · {orientation}",
                            item.segments.unwrap_or(12).clamp(4, 32)
                        ))
                        .into_any_element(),
                );
            }
            Element::Animator(item) => {
                rows.push(
                    div()
                        .text_size(px(10.5))
                        .text_color(c(p.muted))
                        .child(format!(
                            "스프라이트 애니메이션 · {}프레임 · {}fps · {}",
                            item.frames.clamp(2, 64),
                            item.fps.unwrap_or(12.0),
                            if item.loop_animation.unwrap_or(true) {
                                "loop"
                            } else {
                                "once"
                            }
                        ))
                        .into_any_element(),
                );
            }
            Element::Container(item) => {
                let clip_on = item.clip.unwrap_or(true);
                rows.push(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(self.editor_action_button(
                            "ed-container-clip".to_string(),
                            if clip_on {
                                "자르기 (clip): 켜짐"
                            } else {
                                "자르기 (clip): 꺼짐"
                            },
                            clip_on,
                            cx,
                            |this, cx| this.editor_toggle_container_clip(cx),
                        ))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(c(p.muted))
                                .child(format!("자식 {}개", item.children.len())),
                        )
                        .into_any_element(),
                );
                let radius = item.radius.unwrap_or(0.0);
                rows.push(self.editor_cycle_row(
                    "모서리 라운드 (px)",
                    format!("{radius:.0} px"),
                    "ed-container-radius",
                    cx,
                    |this, cx| this.editor_cycle_container_radius(-1.0, cx),
                    |this, cx| this.editor_cycle_container_radius(1.0, cx),
                ));
            }
            _ => {}
        }
        rows.push(self.editor_element_colors_section(cx));
        let resource_key = self.editor_selected().and_then(|element| match element {
            Element::Image(item) => item.resource.clone(),
            Element::Button(item) => Some(item.resource.clone()),
            Element::Animator(item) => Some(item.resource.clone()),
            _ => None,
        });
        if let Some(key) = resource_key {
            let src = self
                .editor
                .as_ref()
                .and_then(|editor| editor.draft.resources.get(&key))
                .map(|resource| resource.src.clone())
                .unwrap_or_default();
            let key_click = key.clone();
            let key_browse = key.clone();
            rows.push(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("리소스 교체 (로컬 이미지 파일)"),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(format!("{key} · {src}")),
                    )
                    .child(
                        div()
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .child(Input::new(&self.editor_resource_path_input).cleanable(true)),
                    )
                    .child(self.editor_action_button(
                        "ed-resource-replace".to_string(),
                        "파일로 교체",
                        false,
                        cx,
                        move |this, cx| this.editor_replace_resource(&key_click, cx),
                    ))
                    .child(self.editor_action_button_window(
                        "ed-resource-browse".to_string(),
                        "파일 선택…",
                        false,
                        cx,
                        move |this, window, cx| {
                            this.editor_browse_resource_replace(&key_browse, window, cx)
                        },
                    ))
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .mt(px(4.))
                .text_size(px(10.))
                .text_color(c(p.dim))
                .child("변경은 초안에만 적용됩니다. '복사본으로 저장'을 누르면 검증 후 새 사용자 스킨으로 저장하고 활성화합니다.")
                .into_any_element(),
        );
        rows.push(self.editor_theme_colors_section(cx));
        rows.push(self.editor_resources_section(cx));
        rows.push(self.editor_skin_info_section(cx));
        v_flex().gap(px(9.)).children(rows).into_any_element()
    }

    /// Shows or updates the floating value tooltip of a skin Knob (`rect` is
    /// the knob rect in rendered skin pixels). `hide_at = None` keeps it
    /// visible until the drag finishes.
    fn show_knob_tooltip(
        &mut self,
        id: &str,
        rect: [f32; 4],
        is_seek: bool,
        value: f32,
        max_value: f32,
        hide_at: Option<Instant>,
    ) {
        self.knob_tooltip = Some(KnobTooltip {
            id: id.to_string(),
            text: format_control_tooltip(is_seek, value, max_value),
            rect,
            hide_at,
        });
    }

    fn begin_knob_drag(
        &mut self,
        id: String,
        rect: [f32; 4],
        bind: String,
        max_bind: Option<String>,
        action: String,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let is_seek = action == "player.seek";
        let max_value = max_bind
            .as_deref()
            .map(|binding| {
                eval_number_binding(binding, &self.state, self.position_ms, self.duration_ms)
            })
            .unwrap_or(1.0)
            .max(0.0);
        if is_seek && max_value <= 0.0 {
            return;
        }
        let current = eval_number_binding(&bind, &self.state, self.position_ms, self.duration_ms)
            .clamp(0.0, max_value);
        if is_seek {
            self.seek_preview = Some(current);
        }
        self.show_knob_tooltip(&id, rect, is_seek, current, max_value, None);
        self.knob_drag = Some(KnobDragState {
            id,
            rect,
            start_y: y,
            start_value: current,
            value: current,
            max_value,
            is_seek,
            action,
        });
        cx.notify();
    }

    fn update_knob_drag(&mut self, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.knob_drag.clone() else {
            return;
        };
        let range = if drag.is_seek { drag.max_value } else { 1.0 };
        let next = (drag.start_value - ((y - drag.start_y) / 140.0) * range)
            .clamp(0.0, drag.max_value.max(0.0));
        if (next - drag.value).abs() < 0.0001 {
            return;
        }
        if let Some(state) = self.knob_drag.as_mut() {
            state.value = next;
        }
        self.show_knob_tooltip(
            &drag.id,
            drag.rect,
            drag.is_seek,
            next,
            drag.max_value,
            None,
        );
        if drag.is_seek {
            self.seek_preview = Some(next);
            self.position_ms = next.round().max(0.0) as u64;
            cx.notify();
        } else {
            self.apply_knob_action(&drag.action, next, window, cx);
            cx.notify();
        }
    }

    fn finish_knob_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.knob_drag.take() else {
            return;
        };
        // Keep the last value visible for 220 ms after releasing the knob.
        if let Some(tooltip) = self.knob_tooltip.as_mut() {
            if tooltip.id == drag.id && tooltip.hide_at.is_none() {
                tooltip.hide_at = Some(Instant::now() + Duration::from_millis(220));
            }
        }
        if drag.is_seek {
            let target = drag.value.clamp(0.0, drag.max_value.max(0.0)).round() as u64;
            self.seek_preview = None;
            self.position_ms = target;
            if let Err(error) = self.core.seek(target) {
                self.notice = Some(error);
            }
            self.sync_from_state(window, cx);
            self.ensure_cover(cx);
        }
        cx.notify();
    }

    fn knob_wheel(
        &mut self,
        id: &str,
        rect: [f32; 4],
        bind: &str,
        max_bind: Option<&str>,
        action: &str,
        delta_y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_seek = action == "player.seek";
        let max_value = max_bind
            .map(|binding| {
                eval_number_binding(binding, &self.state, self.position_ms, self.duration_ms)
            })
            .unwrap_or(1.0)
            .max(0.0);
        if is_seek && max_value <= 0.0 {
            return;
        }
        let current = eval_number_binding(bind, &self.state, self.position_ms, self.duration_ms);
        if self.knob_wheel_id.as_deref() != Some(id) {
            self.knob_wheel_id = Some(id.to_string());
            self.knob_wheel_accum = 0.0;
        }
        self.knob_wheel_accum += delta_y;
        let steps = (self.knob_wheel_accum / 100.0).trunc();
        if steps == 0.0 {
            return;
        }
        self.knob_wheel_accum -= steps * 100.0;
        let step = if is_seek { max_value * 0.02 } else { 0.01 };
        let next = (current - steps * step).clamp(0.0, max_value);
        self.show_knob_tooltip(
            id,
            rect,
            is_seek,
            next,
            max_value,
            Some(Instant::now() + Duration::from_millis(900)),
        );
        if is_seek {
            let target = next.round() as u64;
            self.seek_preview = None;
            self.position_ms = target;
            if let Err(error) = self.core.seek(target) {
                self.notice = Some(error);
            }
            self.sync_from_state(window, cx);
        } else {
            self.apply_knob_action(action, next, window, cx);
        }
        cx.notify();
    }

    fn apply_knob_action(
        &mut self,
        action: &str,
        value: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            "player.setVolume" => {
                let ratio = value.clamp(0.0, 1.0);
                if let Err(error) = self.core.set_volume(ratio) {
                    self.notice = Some(error);
                }
                self.state.volume = ratio;
                if ratio > 0.0 {
                    self.volume_before_mute = Some(ratio);
                }
                self.sync_from_state(window, cx);
            }
            "player.seek" => {
                let target = value.max(0.0).round() as u64;
                self.seek_preview = None;
                self.position_ms = target;
                if let Err(error) = self.core.seek(target) {
                    self.notice = Some(error);
                }
                self.sync_from_state(window, cx);
            }
            _ => {}
        }
    }

    /// Advances the shared VU meter ballistics (fast attack, slower release,
    /// 650 ms peak hold) like the web SkinVuMeter and returns whether anything
    /// visibly changed.
    fn update_vu_meters(&mut self, levels: Option<[f32; 2]>) -> bool {
        let playing = self.state.status == PlaybackStatus::Playing;
        let targets = if playing {
            let raw = levels.unwrap_or([0.0, 0.0]);
            [
                if raw[0].is_finite() {
                    raw[0].clamp(0.0, 1.0)
                } else {
                    0.0
                },
                if raw[1].is_finite() {
                    raw[1].clamp(0.0, 1.0)
                } else {
                    0.0
                },
            ]
        } else {
            [0.0, 0.0]
        };
        let dt = 1.0_f32 / 30.0;
        let now = self.vu_clock.elapsed().as_millis() as u64;
        let mut changed = false;
        for channel in 0..2 {
            let current = self.vu_shown[channel];
            let target = targets[channel];
            let factor = if target > current {
                (dt * 28.0).min(1.0)
            } else {
                (dt * if playing { 7.0 } else { 12.0 }).min(1.0)
            };
            let mut next = current + (target - current) * factor;
            if next < 0.002 {
                next = 0.0;
            }
            if (next - current).abs() > 0.0005 {
                changed = true;
            }
            self.vu_shown[channel] = next;
            let previous_peak = self.vu_peak[channel];
            if playing {
                if next >= self.vu_peak[channel] {
                    self.vu_peak[channel] = next;
                    self.vu_peak_until[channel] = now + 650;
                } else if now > self.vu_peak_until[channel] {
                    self.vu_peak[channel] = next.max(self.vu_peak[channel] - dt * 0.55);
                }
            } else {
                self.vu_peak[channel] = next;
                self.vu_peak_until[channel] = now;
            }
            if (self.vu_peak[channel] - previous_peak).abs() > 0.0005 {
                changed = true;
            }
        }
        changed
    }

    fn toggle_eq_panel(&mut self, cx: &mut Context<Self>) {
        self.eq_open = !self.eq_open;
        cx.notify();
    }

    fn toggle_eq_enabled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = !self.state.eq_enabled;
        match self.core.set_eq_enabled(next) {
            Ok(()) => {
                self.notice = Some(format!("이퀄라이저 {}", if next { "ON" } else { "OFF" }));
            }
            Err(error) => self.notice = Some(error),
        }
        self.sync_from_state(window, cx);
        cx.notify();
    }

    fn apply_eq_preset(
        &mut self,
        label: &str,
        gains: [f32; 10],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.core.set_eq_gains(gains) {
            Ok(()) => self.notice = Some(format!("EQ 프리셋: {label}")),
            Err(error) => self.notice = Some(error),
        }
        self.sync_from_state(window, cx);
        cx.notify();
    }

    fn sync_eq_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (index, slider) in self.eq_sliders.iter().enumerate() {
            let target = self.state.eq_gains.get(index).copied().unwrap_or(0.0);
            slider.update(cx, |state, cx| {
                if (slider_value(state.value()) - target).abs() > 0.01 {
                    state.set_value(target, window, cx);
                }
            });
        }
    }

    fn eq_preset_chip(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        gains: Option<[f32; 10]>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let chip = div()
            .id(SharedString::from(format!("eq-preset-{id}")))
            .px(px(8.))
            .py(px(3.))
            .rounded(px(6.))
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .when(active, |el| el.bg(c(p.accent)).text_color(c(p.cover_bg)))
            .when(!active, |el| {
                el.bg(c(p.panel_alt))
                    .text_color(c(p.muted))
                    .hover(|style| style.bg(c(p.cover_bg)).text_color(c(p.text)))
            })
            .child(label);
        match gains {
            Some(gains) => chip
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.apply_eq_preset(label, gains, window, cx);
                }))
                .into_any_element(),
            None => chip.into_any_element(),
        }
    }

    fn eq_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let enabled = self.state.eq_enabled;
        let preset = eq_preset_for(&self.state.eq_gains);
        let mut chips: Vec<AnyElement> = Vec::new();
        if preset.is_none() {
            chips.push(self.eq_preset_chip("custom", "사용자 지정", true, None, cx));
        }
        for (id, label, gains) in EQ_PRESETS {
            chips.push(self.eq_preset_chip(id, label, preset == Some(id), Some(gains), cx));
        }
        let mut bands: Vec<AnyElement> = Vec::new();
        for (index, label) in EQ_FREQ_LABELS.iter().enumerate() {
            let gain = self.state.eq_gains.get(index).copied().unwrap_or(0.0);
            let gain_color = if gain > 0.25 {
                parse_css_color("#ffc46b").unwrap_or(c(p.accent))
            } else if gain < -0.25 {
                parse_css_color("#7fb5ff").unwrap_or(c(p.muted))
            } else {
                c(p.dim)
            };
            bands.push(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap(px(3.))
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(gain_color)
                            .child(format_gain(gain)),
                    )
                    .child(
                        div()
                            .w(px(28.))
                            .h(px(80.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Slider::new(&self.eq_sliders[index])
                                    .vertical()
                                    .w(px(22.))
                                    .h(px(76.)),
                            ),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(c(p.muted))
                            .child(*label),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .flex_none()
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .px(px(14.))
            .py(px(9.))
            .gap(px(7.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .bg(c(p.accent))
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.cover_bg))
                            .child("EQ"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("이퀄라이저"),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child("10밴드 · ±12dB"),
                    )
                    .child(div().flex_1())
                    .child(self.editor_action_button_window(
                        "eq-reset".to_string(),
                        "초기화",
                        false,
                        cx,
                        |this, window, cx| {
                            this.apply_eq_preset("Flat", EQ_PRESETS[0].2, window, cx)
                        },
                    ))
                    .child(
                        div()
                            .id("eq-power")
                            .w(px(48.))
                            .py(px(5.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(enabled, |el| el.bg(c(p.accent)))
                            .when(!enabled, |el| {
                                el.bg(c(p.panel_alt))
                                    .border_1()
                                    .border_color(c(p.border))
                                    .hover(|style| style.bg(c(p.cover_bg)))
                            })
                            .font(palette_mono_font(&p))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if enabled { c(p.cover_bg) } else { c(p.muted) })
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_eq_enabled(window, cx);
                            }))
                            .child(if enabled { "ON" } else { "OFF" }),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .flex_wrap()
                    .children(chips),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_end()
                    .when(!enabled, |el| el.opacity(0.5))
                    .children(bands),
            )
    }

    fn sync_appearance_color_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (key, input) in &self.appearance_color_inputs {
            let Some((scope, is_title)) = appearance_target(key) else {
                continue;
            };
            let look = self.state.appearance.for_scope(scope);
            let value = if is_title {
                look.title_color.clone()
            } else {
                look.track_color.clone()
            };
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn apply_appearance_custom_color(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((scope, is_title)) = appearance_target(key) else {
            return;
        };
        let raw = self
            .appearance_color_inputs
            .get(key)
            .map(|input| input.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let Some(normalized) = normalize_hex_input(&raw) else {
            self.options_color_error = Some(format!(
                "색상 값이 올바르지 않습니다: '{raw}' — #rrggbb 형식으로 입력하세요"
            ));
            cx.notify();
            return;
        };
        self.options_color_error = None;
        self.set_appearance_color(scope, is_title, &normalized, window, cx);
    }

    fn toggle_portable_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = !self.state.portable;
        let portable_dir = self.portable_dir.clone();
        let default_dir = self.default_dir.clone();
        match self
            .core
            .set_portable_storage(enabled, &portable_dir, &default_dir)
        {
            Ok(()) => {
                self.notice = Some(if enabled {
                    format!("휴대용 저장소 켜짐: {}", portable_dir.display())
                } else {
                    format!("휴대용 저장소 꺼짐: {}", default_dir.display())
                });
                self.sync_from_state(window, cx);
            }
            Err(error) => self.notice = Some(format!("저장 위치 전환 실패: {error}")),
        }
        cx.notify();
    }

    fn toggle_autostart(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let target = !self.autostart_enabled;
        let exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(error) => {
                self.notice = Some(format!(
                    "자동 시작: 실행 파일 경로를 찾을 수 없습니다: {error}"
                ));
                cx.notify();
                return;
            }
        };
        match crate::autostart::set_enabled(target, &exe) {
            Ok(enabled) => {
                self.autostart_enabled = enabled;
                self.notice = Some(if enabled {
                    format!("자동 시작 켜짐: {}", exe.display())
                } else {
                    "자동 시작 꺼짐".to_string()
                });
            }
            Err(error) => self.notice = Some(format!("자동 시작 설정 실패: {error}")),
        }
        cx.notify();
    }

    fn open_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.options_open = true;
        self.options_confirm_clear = false;
        self.options_confirm_delete_skin = None;
        self.options_color_error = None;
        self.sync_appearance_color_inputs(window, cx);
        cx.notify();
    }

    fn close_options(&mut self, cx: &mut Context<Self>) {
        self.options_open = false;
        self.options_confirm_clear = false;
        self.options_confirm_delete_skin = None;
        cx.notify();
    }

    fn options_add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self
            .options_source_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if path.is_empty() {
            self.notice = Some("추가할 음악 폴더 경로를 입력하세요".to_string());
            cx.notify();
            return;
        }
        self.add_music_paths(vec![path], window, cx);
    }

    fn options_remove_source(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.core.remove_source(source) {
            Ok(true) => {
                self.notice = Some(format!("음악 폴더 제외: {source}"));
                self.after_core_change(window, cx);
            }
            Ok(false) => {
                self.notice = Some("이미 제외된 음악 폴더입니다".to_string());
                cx.notify();
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    fn options_clear_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.options_confirm_clear {
            self.options_confirm_clear = true;
            cx.notify();
            return;
        }
        self.options_confirm_clear = false;
        match self.core.remove_all_sources() {
            Ok(count) => {
                self.notice = Some(format!("음악 폴더와 곡 모두 제거됨 ({count}곡)"));
                self.after_core_change(window, cx);
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    fn toggle_option_bool(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if key == "autostart" {
            self.toggle_autostart(window, cx);
            return;
        }
        if key == "portable" {
            self.toggle_portable_storage(window, cx);
            return;
        }
        let result = match key {
            "close-to-tray" => self.core.set_close_to_tray(!self.state.close_to_tray),
            "confirm-delete" => self.core.set_confirm_delete(!self.state.confirm_delete),
            "delete-to-trash" => self.core.set_delete_to_trash(!self.state.delete_to_trash),
            "watch-folders" => self.core.set_watch_folders(!self.state.watch_folders),
            _ => return,
        };
        if let Err(error) = result {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        if key == "close-to-tray" {
            self.sync_tray(cx);
            let enabled = self.core.close_to_tray();
            if enabled == self.flags.tray_active.load(Ordering::SeqCst) {
                self.notice = Some(if enabled {
                    "종료 시 트레이 켜짐 — 창을 닫으면 트레이에 남습니다".to_string()
                } else {
                    "종료 시 트레이 꺼짐 — 트레이 아이콘 제거됨".to_string()
                });
            }
        }
        cx.notify();
    }

    fn options_select_skin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.core.set_skin(id) {
            Ok(()) => {
                self.reload_skin(cx);
                self.sync_from_state(window, cx);
                self.notice = Some(format!("스킨: {id}"));
            }
            Err(error) => self.notice = Some(format!("스킨 변경 실패: {error}")),
        }
        cx.notify();
    }

    fn options_delete_skin(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.options_confirm_delete_skin.as_deref() != Some(id) {
            self.options_confirm_delete_skin = Some(id.to_string());
            cx.notify();
            return;
        }
        self.options_confirm_delete_skin = None;
        match self.core.delete_user_skin(id) {
            Ok(_) => {
                self.reload_skin(cx);
                self.sync_from_state(window, cx);
                self.notice = Some(format!("사용자 스킨 삭제됨: {id}"));
            }
            Err(error) => self.notice = Some(format!("스킨 삭제 실패: {error}")),
        }
        cx.notify();
    }

    fn open_editor_from_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.options_open = false;
        self.open_skin_editor(window, cx);
        self.view = MarketView::Editor;
        cx.notify();
    }

    fn options_nav_item(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let active = self.options_open;
        h_flex()
            .id("nav-Options")
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_options(window, cx)))
            .child(
                Icon::new(IconName::Settings)
                    .size(px(15.))
                    .text_color(if active { c(p.accent) } else { c(p.muted) }),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { c(p.text) } else { c(p.muted) })
                    .child("Options"),
            )
    }

    fn adjust_appearance(
        &mut self,
        scope: AppearanceScope,
        field: &'static str,
        delta: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.state.appearance.for_scope(scope).clone();
        match field {
            "thumbnail" => {
                settings.thumbnail_scale = (settings.thumbnail_scale + delta).clamp(60.0, 160.0);
            }
            "title" => {
                settings.title_size = (settings.title_size + delta).clamp(10.0, 24.0);
            }
            "track" => {
                settings.track_size = (settings.track_size + delta).clamp(9.0, 22.0);
            }
            _ => return,
        }
        match self.core.set_appearance(scope, settings) {
            Ok(()) => self.sync_from_state(window, cx),
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn set_appearance_color(
        &mut self,
        scope: AppearanceScope,
        title: bool,
        color: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.state.appearance.for_scope(scope).clone();
        if title {
            settings.title_color = color.to_string();
        } else {
            settings.track_color = color.to_string();
        }
        match self.core.set_appearance(scope, settings) {
            Ok(()) => self.sync_from_state(window, cx),
            Err(error) => self.notice = Some(error),
        }
        self.sync_appearance_color_inputs(window, cx);
        cx.notify();
    }

    fn reset_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for scope in [AppearanceScope::Library, AppearanceScope::Playlist] {
            if let Err(error) = self
                .core
                .set_appearance(scope, AppearanceSettings::default())
            {
                self.notice = Some(error);
            }
        }
        self.sync_from_state(window, cx);
        self.options_color_error = None;
        self.sync_appearance_color_inputs(window, cx);
        cx.notify();
    }

    fn options_stepper_row(
        &self,
        label: &'static str,
        value: String,
        id: String,
        cx: &mut Context<Self>,
        minus: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
        plus: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = *self.palette();
        h_flex()
            .w_full()
            .gap(px(5.))
            .items_center()
            .child(
                div()
                    .w(px(86.))
                    .flex_none()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.text))
                    .child(label),
            )
            .child(self.editor_action_button_window(format!("{id}-minus"), "−", false, cx, minus))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_align(gpui_kit::TextAlign::Center)
                    .font(palette_mono_font(&p))
                    .text_size(px(10.5))
                    .text_color(c(p.accent))
                    .child(value),
            )
            .child(self.editor_action_button_window(format!("{id}-plus"), "+", false, cx, plus))
            .into_any_element()
    }

    fn options_swatch_row(
        &self,
        scope: AppearanceScope,
        scope_id: &'static str,
        kind: &'static str,
        current: &str,
        swatches: &[&'static str],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let is_title = kind == "title";
        let key = appearance_color_key(scope, is_title);
        let mut items: Vec<AnyElement> = Vec::new();
        for (index, hex) in swatches.iter().enumerate() {
            let selected = current.eq_ignore_ascii_case(hex);
            let color = parse_css_color(hex).unwrap_or(c(p.text));
            let hex_owned = hex.to_string();
            items.push(
                div()
                    .id(SharedString::from(format!(
                        "appr-{scope_id}-{kind}-swatch-{index}"
                    )))
                    .size(px(18.))
                    .flex_none()
                    .rounded_full()
                    .bg(color)
                    .border_2()
                    .border_color(if selected {
                        c(p.accent)
                    } else {
                        c(p.panel_alt)
                    })
                    .cursor_pointer()
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.options_color_error = None;
                        this.set_appearance_color(scope, is_title, &hex_owned, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let swatch_line = h_flex()
            .w_full()
            .gap(px(5.))
            .items_center()
            .child(
                div()
                    .w(px(86.))
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(c(p.muted))
                    .child(if is_title {
                        "제목 색"
                    } else {
                        "곡 목록 색"
                    }),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(5.))
                    .items_center()
                    .flex_wrap()
                    .children(items),
            );
        let preview_color = parse_css_color(current).unwrap_or(c(p.text));
        let custom_line = h_flex()
            .w_full()
            .gap(px(5.))
            .items_center()
            .child(
                div()
                    .w(px(86.))
                    .flex_none()
                    .child(div().size(px(16.)).rounded_full().bg(preview_color)),
            )
            .when_some(self.appearance_color_inputs.get(key), |el, input| {
                el.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .rounded(px(6.))
                        .bg(c(p.panel_alt))
                        .child(Input::new(input).cleanable(true)),
                )
                .child(self.editor_action_button_window(
                    format!("appr-{scope_id}-{kind}-apply"),
                    "적용",
                    false,
                    cx,
                    move |this, window, cx| this.apply_appearance_custom_color(key, window, cx),
                ))
            });
        v_flex()
            .w_full()
            .gap(px(4.))
            .child(swatch_line)
            .child(custom_line)
            .into_any_element()
    }

    fn options_appearance_section(&self, cx: &mut Context<Self>) -> AnyElement {
        const SWATCHES: [&str; 8] = [
            "#e3eaf2", "#c6d2e0", "#ffffff", "#ffc46b", "#7fb5ff", "#8be28b", "#ff8fb1", "#8795a7",
        ];
        let p = *self.palette();
        let scopes = [
            (AppearanceScope::Library, "library", "라이브러리"),
            (AppearanceScope::Playlist, "playlist", "재생목록"),
        ];
        let mut cards: Vec<AnyElement> = Vec::new();
        for (scope, scope_id, scope_label) in scopes {
            let look = self.state.appearance.for_scope(scope).clone();
            let mut rows: Vec<AnyElement> = Vec::new();
            rows.push(self.options_stepper_row(
                "썸네일 크기",
                format!("{:.0}%", look.thumbnail_scale.round()),
                format!("appr-{scope_id}-thumb"),
                cx,
                move |this, window, cx| {
                    this.adjust_appearance(scope, "thumbnail", -5.0, window, cx)
                },
                move |this, window, cx| this.adjust_appearance(scope, "thumbnail", 5.0, window, cx),
            ));
            rows.push(self.options_stepper_row(
                "앨범 제목",
                format_appearance_size(look.title_size),
                format!("appr-{scope_id}-title"),
                cx,
                move |this, window, cx| this.adjust_appearance(scope, "title", -0.5, window, cx),
                move |this, window, cx| this.adjust_appearance(scope, "title", 0.5, window, cx),
            ));
            rows.push(self.options_swatch_row(
                scope,
                scope_id,
                "title",
                &look.title_color,
                &SWATCHES,
                cx,
            ));
            rows.push(self.options_stepper_row(
                "노래 목록",
                format_appearance_size(look.track_size),
                format!("appr-{scope_id}-track"),
                cx,
                move |this, window, cx| this.adjust_appearance(scope, "track", -0.5, window, cx),
                move |this, window, cx| this.adjust_appearance(scope, "track", 0.5, window, cx),
            ));
            rows.push(self.options_swatch_row(
                scope,
                scope_id,
                "track",
                &look.track_color,
                &SWATCHES,
                cx,
            ));
            cards.push(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(6.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(c(p.panel))
                    .border_1()
                    .border_color(c(p.border))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child(scope_label),
                    )
                    .children(rows)
                    .into_any_element(),
            );
        }
        v_flex()
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("화면 설정"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(c(p.muted))
                                    .child(
                                        "앨범 제목·노래 목록의 크기(px)와 색(스와치 또는 #rrggbb 직접 입력), 썸네일 크기(%)를 라이브러리와 재생목록 각각 조절합니다.",
                                    ),
                            ),
                    )
                    .child(self.editor_action_button_window(
                        "appr-reset".to_string(),
                        "기본값",
                        false,
                        cx,
                        |this, window, cx| this.reset_appearance(window, cx),
                    )),
            )
            .when_some(self.options_color_error.clone(), |el, error| {
                el.child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(c(p.panel))
                        .border_1()
                        .border_color(c(p.accent_alt))
                        .text_size(px(10.5))
                        .text_color(c(p.text))
                        .child(error),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .items_start()
                    .children(cards),
            )
            .into_any_element()
    }

    fn options_section(
        &self,
        title: &'static str,
        subtitle: Option<&'static str>,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let p = *self.palette();
        let mut head = v_flex().gap(px(2.)).child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(c(p.text))
                .child(title),
        );
        if let Some(subtitle) = subtitle {
            head = head.child(
                div()
                    .text_size(px(10.5))
                    .text_color(c(p.muted))
                    .child(subtitle),
            );
        }
        v_flex()
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.border))
            .child(head)
            .children(children)
            .into_any_element()
    }

    fn options_toggle_row(
        &self,
        key: &'static str,
        name: &'static str,
        sub: impl Into<SharedString>,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        h_flex()
            .w_full()
            .gap(px(12.))
            .items_center()
            .px(px(4.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(c(p.muted))
                            .child(sub.into()),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("opt-toggle-{key}")))
                    .w(px(38.))
                    .h(px(22.))
                    .flex_none()
                    .rounded_full()
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .when(on, |el| el.justify_end().bg(c(p.accent)))
                    .when(!on, |el| el.justify_start().bg(c(p.cover_bg)))
                    .border_1()
                    .border_color(if on { c(p.accent) } else { c(p.border) })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.toggle_option_bool(key, window, cx);
                    }))
                    .child(div().size(px(16.)).rounded_full().bg(if on {
                        c(p.cover_bg)
                    } else {
                        c(p.muted)
                    })),
            )
            .into_any_element()
    }

    /// Options → 업데이트: checks the Tauri static updater manifest (same
    /// endpoint as the Tauri app, `MOMSORY_UPDATER_ENDPOINT` overrides it) and
    /// offers to open the installer URL; no installer download/verification.
    fn options_update_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let state = &self.update_state;
        let mut status = v_flex().flex_1().min_w(px(0.)).gap(px(3.));
        if let Some(error) = state.error.as_ref() {
            status = status.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(p.accent_alt))
                    .child(format!("업데이트 확인 실패: {error}")),
            );
        } else if state.loading {
            status = status.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(p.muted))
                    .child("업데이트 매니페스트를 확인하는 중…"),
            );
        } else if let Some(info) = state.info.as_ref() {
            status = status.child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p.accent))
                    .child(format!(
                        "새 버전 v{} 사용 가능 (현재 v{})",
                        info.version, info.current_version
                    )),
            );
            if !info.notes.is_empty() {
                status = status.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(c(p.muted))
                        .child(info.notes.clone()),
                );
            }
            if !info.pub_date.is_empty() {
                status = status.child(
                    div()
                        .text_size(px(9.5))
                        .text_color(c(p.dim))
                        .child(format!("게시: {}", info.pub_date)),
                );
            }
        } else if state.checked {
            status = status.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(p.muted))
                    .child(format!(
                        "최신 버전을 사용 중입니다: v{}",
                        updater::CURRENT_VERSION
                    )),
            );
        } else {
            status = status.child(
                div()
                    .text_size(px(11.))
                    .text_color(c(p.muted))
                    .child(format!(
                        "현재 버전 v{} · GitHub Releases의 최신 매니페스트와 비교합니다",
                        updater::CURRENT_VERSION
                    )),
            );
        }
        let mut row = h_flex()
            .w_full()
            .gap(px(8.))
            .items_center()
            .child(status)
            .child(
                Button::new("options-update-check")
                    .secondary()
                    .compact()
                    .icon(IconName::RefreshCw)
                    .loading(state.loading)
                    .label(if state.loading {
                        "확인 중…"
                    } else {
                        "업데이트 확인"
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.check_for_updates(cx);
                    })),
            );
        if let Some(info) = state.info.as_ref() {
            let url = info.url.clone();
            if state.verifying {
                row = row.child(
                    Button::new("options-update-download")
                        .primary()
                        .compact()
                        .loading(true)
                        .label("받는 중…"),
                );
            } else if state.staged.is_some() {
                row = row.child(
                    Button::new("options-update-install")
                        .primary()
                        .compact()
                        .label("설치 시작")
                        .tooltip("검증된 설치 파일을 /P /UPDATE로 실행하고 앱을 종료합니다")
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.launch_staged_update(cx);
                        })),
                );
            } else {
                row = row.child(
                    Button::new("options-update-download")
                        .primary()
                        .compact()
                        .label(if state.install_error.is_some() {
                            "다시 다운로드"
                        } else {
                            "다운로드 & 검증"
                        })
                        .tooltip(
                            "설치 파일을 내려받아 minisign 서명을 검증합니다 (검증 전에는 실행하지 않습니다)",
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.download_update(cx);
                        })),
                );
            }
            row = row.child(
                Button::new("options-update-open")
                    .secondary()
                    .compact()
                    .label("브라우저에서 열기")
                    .tooltip("기본 브라우저에서 최신 릴리스의 설치 파일 URL을 엽니다")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.open_update_url(url.clone(), cx);
                    })),
            );
        }
        let mut extra: Vec<AnyElement> = Vec::new();
        if state.verifying {
            let (downloaded, total) = state.progress.unwrap_or((0, None));
            let progress_text = match total {
                Some(total) if total > 0 => format!(
                    "설치 파일 다운로드 중… {} / {} ({}%)",
                    format_update_bytes(downloaded),
                    format_update_bytes(total),
                    ((downloaded.min(total) as f64 / total as f64) * 100.0).round() as i64
                ),
                _ => format!("설치 파일 다운로드 중… {}", format_update_bytes(downloaded)),
            };
            extra.push(
                div()
                    .text_size(px(10.5))
                    .text_color(c(p.muted))
                    .child(progress_text)
                    .into_any_element(),
            );
        }
        if let Some(error) = state.install_error.as_ref() {
            extra.push(
                div()
                    .text_size(px(10.5))
                    .text_color(c(p.accent_alt))
                    .child(format!("업데이트 설치 준비 실패: {error}"))
                    .into_any_element(),
            );
        }
        if let Some(staged) = state.staged.as_ref() {
            extra.push(
                div()
                    .text_size(px(10.5))
                    .text_color(c(p.accent))
                    .child(format!(
                        "minisign 서명 검증 완료 · v{} · {} · {} — '설치 시작'을 누르면 설치 파일(/P /UPDATE)을 실행하고 앱을 종료합니다",
                        staged.version,
                        format_update_bytes(staged.bytes),
                        staged.path.display()
                    ))
                    .into_any_element(),
            );
        }
        let hint = format!(
            "매니페스트: {} · 환경 변수 {} 로 변경 · 서명 공개 키: {} (환경 변수 {} 로 재정의) · 서명은 tauri-plugin-updater와 같은 minisign(Ed25519) 키로 검증합니다",
            updater::resolve_endpoint(),
            updater::ENDPOINT_ENV,
            if std::env::var(updater::PUBKEY_ENV)
                .ok()
                .is_some_and(|value| !value.trim().is_empty())
            {
                "환경 변수 값"
            } else {
                "tauri.conf.json 내장 키"
            },
            updater::PUBKEY_ENV
        );
        let mut children = vec![row.into_any_element()];
        children.extend(extra);
        children.push(
            div()
                .text_size(px(9.5))
                .text_color(c(p.dim))
                .child(hint)
                .into_any_element(),
        );
        self.options_section("업데이트", None, children)
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let mut body: Vec<AnyElement> = Vec::new();

        // ---- music folders ----
        let mut source_children: Vec<AnyElement> = Vec::new();
        source_children.push(
            h_flex()
                .w_full()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .rounded(px(8.))
                        .bg(c(p.panel))
                        .child(Input::new(&self.options_source_input).cleanable(true)),
                )
                .child(self.editor_action_button_window(
                    "opt-source-browse".to_string(),
                    "폴더 선택…",
                    false,
                    cx,
                    |this, window, cx| this.options_browse_sources(window, cx),
                ))
                .child(self.editor_action_button_window(
                    "opt-source-add".to_string(),
                    "경로 추가",
                    true,
                    cx,
                    |this, window, cx| this.options_add_source(window, cx),
                ))
                .into_any_element(),
        );
        source_children.push(
            h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(
                    div()
                        .font(palette_mono_font(&p))
                        .text_size(px(10.))
                        .text_color(c(p.dim))
                        .child(format!(
                            "라이브러리 {}곡 · 음악 폴더 {}개",
                            self.state.library_tracks.len(),
                            self.state.sources.len()
                        )),
                )
                .child(div().flex_1())
                .child(self.editor_action_button_window(
                    "opt-source-clear".to_string(),
                    if self.options_confirm_clear {
                        "정말 모두 제거? (한 번 더 클릭)"
                    } else {
                        "모두 제거"
                    },
                    false,
                    cx,
                    |this, window, cx| this.options_clear_sources(window, cx),
                ))
                .into_any_element(),
        );
        if self.state.sources.is_empty() {
            source_children.push(
                div()
                    .px(px(4.))
                    .text_size(px(10.5))
                    .text_color(c(p.muted))
                    .child("지정된 음악 폴더가 없습니다. 위에 경로를 입력해 추가하세요.")
                    .into_any_element(),
            );
        }
        for (index, source) in self.state.sources.iter().enumerate() {
            let source_remove = source.clone();
            source_children.push(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(c(p.panel))
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(13.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.5))
                            .text_color(c(p.text))
                            .child(source.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("opt-source-remove-{index}")))
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.cover_bg)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.options_remove_source(&source_remove, window, cx);
                            }))
                            .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.muted))),
                    )
                    .into_any_element(),
            );
        }
        body.push(self.options_section(
            "음악 폴더",
            Some("경로를 추가하면 하위 폴더의 오디오 파일을 모두 읽어 라이브러리로 정리합니다. 제외해도 파일은 삭제되지 않습니다."),
            source_children,
        ));

        // ---- environment toggles ----
        let env_children = vec![
            self.options_toggle_row(
                "close-to-tray",
                "종료 시 트레이",
                "켜면 창을 닫아도 트레이에 남습니다 · 트레이 메뉴: 열기 / 재생·일시정지 / 다음 / 이전 / 종료",
                self.state.close_to_tray,
                cx,
            ),
            self.options_toggle_row(
                "confirm-delete",
                "삭제 시 확인",
                "삭제 전에 확인 메시지를 표시합니다 (기본 켜짐)",
                self.state.confirm_delete,
                cx,
            ),
            self.options_toggle_row(
                "delete-to-trash",
                "삭제 시 휴지통으로 이동",
                "끄면 재생목록에서만 삭제 · 켜면 실제 파일을 Windows 휴지통으로 이동",
                self.state.delete_to_trash,
                cx,
            ),
            self.options_toggle_row(
                "watch-folders",
                "폴더 변경 감시",
                "음악 폴더의 파일 추가·삭제·변경을 감지해 자동으로 반영합니다",
                self.state.watch_folders,
                cx,
            ),
            self.options_toggle_row(
                "autostart",
                "Windows 시작 시 자동 실행",
                "로그인하면 momsory-gpui를 자동으로 시작합니다 (HKCU Run 항목)",
                self.autostart_enabled,
                cx,
            ),
            self.options_toggle_row(
                "portable",
                "휴대용 저장소",
                format!(
                    "설정과 라이브러리 인덱스를 실행 파일 옆에 저장합니다 · 현재: {}",
                    self.state
                        .storage_dir
                        .clone()
                        .unwrap_or_else(|| self.default_dir.display().to_string())
                ),
                self.state.portable,
                cx,
            ),
        ];
        body.push(self.options_section("환경 설정", None, env_children));
        body.push(self.options_appearance_section(cx));

        // ---- skins ----
        let mut skin_children: Vec<AnyElement> = Vec::new();
        let armed_skin = self.options_confirm_delete_skin.clone();
        for skin in &self.state.skins {
            let active = skin.id == self.state.active_skin;
            let skin_id_select = skin.id.clone();
            let skin_id_delete = skin.id.clone();
            let armed = armed_skin.as_deref() == Some(skin.id.as_str());
            let row = h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(c(p.panel))
                .when(active, |el| el.border_1().border_color(c(p.accent)))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("opt-skin-select-{}", skin.id)))
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(8.))
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.options_select_skin(&skin_id_select, window, cx);
                        }))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if active { c(p.accent) } else { c(p.text) })
                                .child(skin.name.clone()),
                        )
                        .child(
                            div()
                                .font(palette_mono_font(&p))
                                .text_size(px(9.5))
                                .text_color(c(p.dim))
                                .child(skin.id.clone()),
                        )
                        .when(active, |el| {
                            el.child(div().size(px(6.)).rounded_full().bg(c(p.accent)))
                        }),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(if skin.built_in {
                            c(p.panel_alt)
                        } else {
                            c(p.accent).opacity(0.22)
                        })
                        .text_size(px(9.))
                        .text_color(c(p.muted))
                        .child(if skin.built_in { "내장" } else { "사용자" }),
                );
            let row = if skin.built_in {
                row
            } else {
                row.child(
                    div()
                        .id(SharedString::from(format!("opt-skin-delete-{}", skin.id)))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(if armed {
                            c(p.accent_alt)
                        } else {
                            c(p.panel_alt)
                        })
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p.text))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.options_delete_skin(&skin_id_delete, window, cx);
                        }))
                        .child(if armed { "정말 삭제?" } else { "삭제" }),
                )
            };
            skin_children.push(row.into_any_element());
        }
        skin_children.push(
            h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(self.editor_action_button_window(
                    "opt-open-editor".to_string(),
                    "Skin Maker 열기",
                    true,
                    cx,
                    |this, window, cx| this.open_editor_from_options(window, cx),
                ))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(c(p.dim))
                        .child("선택한 스킨은 즉시 적용되고 설정에 저장됩니다."),
                )
                .into_any_element(),
        );
        body.push(self.options_section(
            "스킨",
            Some("스킨을 클릭하면 즉시 적용됩니다. 사용자 스킨 삭제는 Windows 휴지통으로 이동합니다."),
            skin_children,
        ));

        // ---- shortcuts ----
        let enabled_plugins = self
            .state
            .plugins
            .iter()
            .filter(|plugin| plugin.enabled)
            .count();
        let total_plugins = self.state.plugins.len();
        let shortcuts = vec![
            h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(self.editor_action_button(
                    "opt-open-plugins".to_string(),
                    format!("Plugin Market 열기 ({enabled_plugins}/{total_plugins} 사용)"),
                    false,
                    cx,
                    |this, cx| {
                        this.options_open = false;
                        this.view = MarketView::Plugins;
                        cx.notify();
                    },
                ))
                .child(self.editor_action_button(
                    "opt-open-themes".to_string(),
                    "Theme Gallery 열기",
                    false,
                    cx,
                    |this, cx| {
                        this.options_open = false;
                        this.view = MarketView::Themes;
                        cx.notify();
                    },
                ))
                .into_any_element(),
        ];
        body.push(self.options_section("플러그인 · 테마", None, shortcuts));
        body.push(self.options_update_section(cx));
        body.push(
            div()
                .text_size(px(10.))
                .text_color(c(p.dim))
                .child("설정은 프로토타입 설정 파일(settings.json)에 즉시 저장됩니다.")
                .into_any_element(),
        );

        div()
            .id("options-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(c(p.bg).opacity(0.72))
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(720.))
                    .max_h(px(664.))
                    .rounded(px(16.))
                    .bg(c(p.panel))
                    .border_1()
                    .border_color(c(p.border))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .flex_none()
                            .px(px(16.))
                            .py(px(11.))
                            .gap(px(8.))
                            .items_center()
                            .border_b_1()
                            .border_color(c(p.border_soft))
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .bg(c(p.accent))
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.cover_bg))
                                    .child("OPTIONS"),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("옵션"),
                            )
                            .child(div().flex_1())
                            .child(self.editor_action_button(
                                "options-close".to_string(),
                                "닫기",
                                false,
                                cx,
                                |this, cx| this.close_options(cx),
                            )),
                    )
                    .child(
                        div()
                            .id("options-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .min_w(px(0.))
                            .overflow_y_scroll()
                            .p(px(14.))
                            .child(v_flex().w_full().gap(px(12.)).children(body)),
                    ),
            )
            .into_any_element()
    }

    fn after_core_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    /// Runs a declarative skin button action against the real `AppCore`.
    fn handle_skin_action(
        &mut self,
        action: &str,
        pointer: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            "player.togglePlay" => self.toggle_play(window, cx),
            "player.play" => {
                if self.state.status != PlaybackStatus::Playing {
                    self.toggle_play(window, cx);
                }
            }
            "player.pause" => {
                if self.state.status == PlaybackStatus::Playing {
                    self.toggle_play(window, cx);
                }
            }
            "player.next" => self.step_track(true, window, cx),
            "player.previous" => self.step_track(false, window, cx),
            "player.stop" => self.stop(window, cx),
            "player.toggleShuffle" => {
                let next = !self.state.shuffle;
                if let Err(error) = self.core.set_shuffle(next) {
                    self.notice = Some(error);
                }
                self.after_core_change(window, cx);
            }
            "player.cycleRepeat" => {
                let next = match self.state.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                if let Err(error) = self.core.set_repeat_mode(next) {
                    self.notice = Some(error);
                }
                self.after_core_change(window, cx);
            }
            "player.toggleEq" => self.toggle_eq_panel(cx),
            "player.cycleReplayGain" => {
                let next = match self.state.replay_gain {
                    ReplayGainMode::Off => ReplayGainMode::Track,
                    ReplayGainMode::Track => ReplayGainMode::Album,
                    ReplayGainMode::Album => ReplayGainMode::Off,
                };
                if let Err(error) = self.core.set_replay_gain_mode(next) {
                    self.notice = Some(error);
                }
                self.after_core_change(window, cx);
            }
            "player.toggleMute" => self.toggle_mute(window, cx),
            "ui.toggleLibrary" => {
                let hidden = !self.library_hidden;
                match self.core.set_library_hidden(hidden) {
                    Ok(()) => {
                        self.state = self.core.state();
                        self.library_hidden = self.state.layout.panel_hidden(PanelId::Library);
                        self.playlist_hidden = self.state.layout.panel_hidden(PanelId::Playlist);
                        self.sidebar_resize = None;
                    }
                    Err(error) => self.notice = Some(error),
                }
                cx.notify();
            }
            "ui.togglePlaylist" => {
                let hidden = !self.playlist_hidden;
                match self.core.set_playlist_hidden(hidden) {
                    Ok(()) => {
                        self.state = self.core.state();
                        self.library_hidden = self.state.layout.panel_hidden(PanelId::Library);
                        self.playlist_hidden = self.state.layout.panel_hidden(PanelId::Playlist);
                    }
                    Err(error) => self.notice = Some(error),
                }
                cx.notify();
            }
            "ui.openOptions" => self.open_options(window, cx),
            "ui.openLayout" => {
                if self.layout_menu_open {
                    self.layout_menu_open = false;
                    self.layout_menu_anchor = None;
                } else {
                    self.layout_menu_open = true;
                    self.layout_menu_anchor = pointer;
                }
                self.vu_menu = None;
                self.track_menu = None;
                cx.notify();
            }
            "window.minimize" => window.minimize_window(),
            "window.close" => self.quit_app(cx),
            _ => {}
        }
    }

    fn skin_elements(
        &self,
        elements: &[Element],
        skin: &SkinModel,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        elements
            .iter()
            .filter_map(|element| self.skin_element(element, skin, cx))
            .collect()
    }

    /// Paints one declarative skin element (`skins/<id>/skin.json`) with GPUI.
    fn skin_element(
        &self,
        element: &Element,
        skin: &SkinModel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = *self.palette();
        let duration = self.duration_ms;
        let position = self.position_ms;
        match element {
            Element::Image(item) => {
                let visible = item
                    .visible_when
                    .as_deref()
                    .map(|binding| {
                        eval_bool_binding(
                            binding,
                            &self.state,
                            self.library_hidden,
                            self.playlist_hidden,
                            self.eq_open,
                        )
                    })
                    .unwrap_or(true);
                if !visible {
                    return None;
                }
                let rect = item.rect;
                let mut node = div()
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]));
                if let Some(opacity) = item.opacity {
                    node = node.opacity(opacity);
                }
                if let Some(radius) = item.radius {
                    node = node.rounded(px(radius)).overflow_hidden();
                }
                if let Some(resource) = &item.resource {
                    let loaded = self
                        .editor
                        .as_ref()
                        .map(|editor| &editor.preview_skin)
                        .or(self.skin.as_ref())?;
                    let image = if let Some(inset) = item.inset {
                        loaded.nine_slice_image(resource, inset, rect[2], rect[3])
                    } else {
                        loaded.images.get(resource).cloned()
                    }?;
                    return Some(
                        node.child(img(image).size_full().object_fit(ObjectFit::Fill))
                            .into_any_element(),
                    );
                }
                let token = match self.state.status {
                    PlaybackStatus::Playing => {
                        item.color_playing.as_deref().or(item.color.as_deref())
                    }
                    PlaybackStatus::Paused => {
                        item.color_paused.as_deref().or(item.color.as_deref())
                    }
                    PlaybackStatus::Stopped => item.color.as_deref(),
                };
                let color = resolve_color(skin, token, c(p.dim));
                Some(node.bg(color).into_any_element())
            }
            Element::Text(item) => {
                let raw = item
                    .bind
                    .as_deref()
                    .map(|binding| eval_text_binding(binding, &self.state, position, duration))
                    .unwrap_or_default();
                let mut text = if raw.is_empty() {
                    item.fallback
                        .clone()
                        .or_else(|| item.text.clone())
                        .unwrap_or_default()
                } else {
                    raw
                };
                let style = item.style.as_ref();
                if style.and_then(|style| style.uppercase).unwrap_or(false) {
                    text = text.to_uppercase();
                }
                let font_token = style
                    .and_then(|style| style.font.as_deref())
                    .and_then(|token| skin.theme.fonts.get(token))
                    .map(String::as_str);
                let mut font = parse_font(font_token);
                if let Some(size) = style.and_then(|style| style.font_size) {
                    font.size = size.clamp(4.0, 400.0);
                }
                let color = resolve_color(
                    skin,
                    style.and_then(|style| style.color.as_deref()),
                    c(p.text),
                );
                let align = text_align_of(style.and_then(|style| style.align));
                let rect = item.rect;
                let mut node = div()
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .flex()
                    .items_center()
                    .overflow_hidden();
                if let Some(opacity) = style.and_then(|style| style.opacity) {
                    node = node.opacity(opacity);
                }
                let label = div()
                    .w_full()
                    .truncate()
                    .text_align(align)
                    .font_family(SharedString::from(font.family))
                    .font_weight(FontWeight(font.weight))
                    .text_size(px(font.size))
                    .text_color(color)
                    .child(text);
                Some(node.child(label).into_any_element())
            }
            Element::Button(item) => {
                let disabled = item
                    .disabled_when
                    .as_deref()
                    .map(|binding| {
                        eval_bool_binding(
                            binding,
                            &self.state,
                            self.library_hidden,
                            self.playlist_hidden,
                            self.eq_open,
                        )
                    })
                    .unwrap_or(false);
                let active = item
                    .active_when
                    .as_deref()
                    .map(|binding| {
                        eval_bool_binding(
                            binding,
                            &self.state,
                            self.library_hidden,
                            self.playlist_hidden,
                            self.eq_open,
                        )
                    })
                    .unwrap_or(false);
                let mut key = item.resource.as_str();
                if disabled {
                    if let Some(resource) = item.disabled_resource.as_deref() {
                        key = resource;
                    }
                } else if let Some(alternate) = &item.alternate {
                    if eval_bool_binding(
                        &alternate.when,
                        &self.state,
                        self.library_hidden,
                        self.playlist_hidden,
                        self.eq_open,
                    ) {
                        key = alternate.resource.as_str();
                    }
                }
                let image = self
                    .skin
                    .as_ref()
                    .and_then(|loaded| loaded.images.get(key).cloned());
                let action = item.action.clone();
                let rect = item.rect;
                let click_enabled = !disabled;
                let mut node = div()
                    .id(SharedString::from(format!("skin-button-{}", item.id)))
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(active, |el| el.bg(c(p.accent).opacity(0.22)))
                    .when(disabled, |el| el.opacity(0.32))
                    .when(!disabled, |el| el.hover(|style| style.opacity(0.82)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if click_enabled {
                            this.handle_skin_action(
                                &action,
                                click_event_position(event),
                                window,
                                cx,
                            );
                        }
                    }));
                if let Some(image) = image {
                    node = node.child(img(image).size_full().object_fit(ObjectFit::Fill));
                }
                Some(node.into_any_element())
            }
            Element::Slider(item) | Element::SeekBar(item) => {
                let is_seek = item.action == "player.seek" || item.bind == "player.positionMs";
                let entity = if is_seek { &self.seek } else { &self.volume };
                let disabled = is_seek
                    && (self.duration_ms == 0 || self.state.status == PlaybackStatus::Stopped);
                let rect = item.rect;
                let slider = Slider::new(entity).disabled(disabled).w_full().h_full();
                Some(
                    div()
                        .absolute()
                        .left(px(rect[0]))
                        .top(px(rect[1]))
                        .w(px(rect[2]))
                        .h(px(rect[3]))
                        .child(slider)
                        .into_any_element(),
                )
            }
            Element::CoverArt(item) => {
                let rect = item.rect;
                let radius = item.radius.unwrap_or(0.0);
                let mut node = div()
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .rounded(px(radius))
                    .overflow_hidden();
                if let Some(image) = self.cover.clone() {
                    node = node.child(img(image).size_full().object_fit(ObjectFit::Cover));
                } else {
                    let placeholder = match item.placeholder.unwrap_or(CoverPlaceholder::Note) {
                        CoverPlaceholder::Vinyl => {
                            let disc = (rect[2].min(rect[3]) * 0.62).max(18.0);
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(c(p.cover_bg))
                                .child(
                                    div()
                                        .size(px(disc))
                                        .rounded_full()
                                        .bg(c(p.bg))
                                        .border_1()
                                        .border_color(c(p.border))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .size(px((disc * 0.3).max(6.0)))
                                                .rounded_full()
                                                .bg(c(p.accent)),
                                        ),
                                )
                                .into_any_element()
                        }
                        CoverPlaceholder::Note => div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(c(p.cover_bg))
                            .child(
                                Icon::new(IconName::Music2)
                                    .size(px((rect[2].min(rect[3]) * 0.3).max(14.0)))
                                    .text_color(c(p.dim)),
                            )
                            .into_any_element(),
                    };
                    node = node.child(placeholder);
                }
                Some(node.into_any_element())
            }
            Element::Spectrum(item) => {
                let rect = item.rect;
                if let Some(overlay) = self.analog_vu_overlay(rect, cx) {
                    return Some(overlay);
                }
                if let Some(overlay) = self.visualizer_overlay(rect) {
                    return Some(overlay);
                }
                let bars = item.bars.unwrap_or(24).clamp(8, 64) as usize;
                let gap = item
                    .style
                    .as_ref()
                    .and_then(|style| style.gap)
                    .unwrap_or(2.0);
                let low = resolve_color(
                    skin,
                    item.style
                        .as_ref()
                        .and_then(|style| style.low_color.as_deref()),
                    c(p.accent_alt),
                );
                let high = resolve_color(
                    skin,
                    item.style
                        .as_ref()
                        .and_then(|style| style.high_color.as_deref()),
                    c(p.accent),
                );
                let spectrum = self.spectrum;
                let mut nodes = Vec::with_capacity(bars);
                for index in 0..bars {
                    let source = index * spectrum.len() / bars;
                    let value = spectrum
                        .get(source.min(spectrum.len().saturating_sub(1)))
                        .copied()
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0);
                    let height = (2.0 + value * (rect[3] - 2.0)).max(2.0);
                    let amount = if bars > 1 {
                        index as f32 / (bars - 1) as f32
                    } else {
                        0.0
                    };
                    nodes.push(
                        div()
                            .flex_1()
                            .h(px(height))
                            .rounded(px(1.5))
                            .bg(lerp_color(low, high, amount))
                            .into_any_element(),
                    );
                }
                Some(
                    div()
                        .absolute()
                        .left(px(rect[0]))
                        .top(px(rect[1]))
                        .w(px(rect[2]))
                        .h(px(rect[3]))
                        .flex()
                        .items_end()
                        .gap(px(gap))
                        .children(nodes)
                        .into_any_element(),
                )
            }
            Element::Container(item) => {
                let children = self.skin_elements(&item.children, skin, cx);
                let rect = item.rect;
                let clip = item.clip.unwrap_or(true);
                let radius = item.radius.unwrap_or(0.0);
                let mut node = div()
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .relative();
                if clip {
                    node = node.overflow_hidden();
                    if radius > 0.0 {
                        node = node.rounded(px(radius));
                    }
                }
                Some(node.children(children).into_any_element())
            }
            Element::Knob(item) => {
                let rect = item.rect;
                let is_seek = item.action == "player.seek" || item.bind == "player.positionMs";
                let max_value = item
                    .max_bind
                    .as_deref()
                    .map(|binding| eval_number_binding(binding, &self.state, position, duration))
                    .unwrap_or(1.0)
                    .max(0.0);
                let mut current = eval_number_binding(&item.bind, &self.state, position, duration);
                if let Some(drag) = self.knob_drag.as_ref() {
                    if drag.id == item.id {
                        current = drag.value;
                    }
                }
                let inactive = is_seek && max_value <= 0.0;
                let ratio = if max_value <= 0.0 {
                    0.0
                } else {
                    (current / max_value).clamp(0.0, 1.0)
                };
                let style = item.style.as_ref();
                let track_color = resolve_color(
                    skin,
                    style.and_then(|style| style.track_color.as_deref()),
                    parse_css_color("#2a3644").unwrap_or(c(p.border)),
                );
                let fill_color = resolve_color(
                    skin,
                    style.and_then(|style| style.fill_color.as_deref()),
                    parse_css_color("#ffa42b").unwrap_or(c(p.accent)),
                );
                let thumb_color = resolve_color(
                    skin,
                    style.and_then(|style| style.thumb_color.as_deref()),
                    parse_css_color("#e9eef5").unwrap_or(c(p.text)),
                );
                let size = rect[2].min(rect[3]).max(2.0);
                let ring = {
                    let width = style
                        .and_then(|style| style.track_height)
                        .unwrap_or_else(|| (size * 0.12).max(4.0));
                    ((width / size) * 100.0).clamp(3.0, 18.0)
                };
                let arc_radius = 44.0 - ring / 2.0;
                let cap_radius = (arc_radius - ring * 1.05).max(4.0);
                let loaded = self
                    .editor
                    .as_ref()
                    .map(|editor| &editor.preview_skin)
                    .or(self.skin.as_ref());
                let track_image = style
                    .and_then(|style| style.track_resource.as_deref())
                    .and_then(|key| loaded.and_then(|skin| skin.images.get(key).cloned()));
                let cap_image = style
                    .and_then(|style| style.cap_resource.as_deref())
                    .and_then(|key| loaded.and_then(|skin| skin.images.get(key).cloned()));

                // Same geometry as the web SkinKnob: 270-degree ring from
                // 135deg, round caps, center cap + value indicator.
                let start = 135.0_f32;
                let cap_round = ring / 2.0;
                let mut arcs: Vec<(Vec<(f32, f32)>, Hsla)> = Vec::new();
                arcs.push((
                    knob_ring_polygon(arc_radius, ring, start, 270.0),
                    track_color,
                ));
                for angle in [start, start + 270.0] {
                    let rad = angle.to_radians();
                    arcs.push((
                        knob_circle_polygon(
                            50.0 + arc_radius * rad.cos(),
                            50.0 + arc_radius * rad.sin(),
                            cap_round,
                        ),
                        track_color,
                    ));
                }
                if ratio > 0.001 {
                    let sweep = 270.0 * ratio;
                    arcs.push((
                        knob_ring_polygon(arc_radius, ring, start, sweep),
                        fill_color,
                    ));
                    for angle in [start, start + sweep] {
                        let rad = angle.to_radians();
                        arcs.push((
                            knob_circle_polygon(
                                50.0 + arc_radius * rad.cos(),
                                50.0 + arc_radius * rad.sin(),
                                cap_round,
                            ),
                            fill_color,
                        ));
                    }
                }
                if cap_image.is_none() {
                    arcs.push((
                        knob_circle_polygon(50.0, 50.0, cap_radius + 1.0),
                        Hsla::from(rgb(0x000000)).opacity(0.42),
                    ));
                    arcs.push((
                        knob_circle_polygon(50.0, 50.0, (cap_radius - 1.0).max(0.5)),
                        thumb_color,
                    ));
                    arcs.push((
                        knob_circle_polygon(50.0, 50.0, (cap_radius - 4.0).max(1.0)),
                        Hsla::from(rgb(0xffffff)).opacity(0.18),
                    ));
                }

                let indicator_rad = (135.0 + 270.0 * ratio).to_radians();
                let (cos, sin) = (indicator_rad.cos(), indicator_rad.sin());
                let p1 = (
                    50.0 + cos * cap_radius * 0.25,
                    50.0 + sin * cap_radius * 0.25,
                );
                let p2 = (
                    50.0 + cos * cap_radius * 0.72,
                    50.0 + sin * cap_radius * 0.72,
                );
                let indicator_width = (ring * 0.42).max(2.0);
                let quad = knob_line_quad(p1.0, p1.1, p2.0, p2.1, indicator_width);
                let mut indicator: Vec<(Vec<(f32, f32)>, Hsla)> = Vec::new();
                indicator.push((quad.to_vec(), fill_color));
                indicator.push((
                    knob_circle_polygon(p1.0, p1.1, indicator_width / 2.0),
                    fill_color,
                ));
                indicator.push((
                    knob_circle_polygon(p2.0, p2.1, indicator_width / 2.0),
                    fill_color,
                ));
                indicator.push((
                    knob_circle_polygon(50.0, 50.0, (ring * 0.32).max(2.0)),
                    fill_color,
                ));

                let drag_id = item.id.clone();
                let drag_bind = item.bind.clone();
                let drag_max_bind = item.max_bind.clone();
                let drag_action = item.action.clone();
                let wheel_id = item.id.clone();
                let wheel_bind = item.bind.clone();
                let wheel_max_bind = item.max_bind.clone();
                let wheel_action = item.action.clone();
                let focus_id = item.id.clone();
                let focus_bind = item.bind.clone();
                let focus_max_bind = item.max_bind.clone();
                let focus_action = item.action.clone();
                let focused = self
                    .knob_keyboard
                    .as_ref()
                    .is_some_and(|state| state.id == item.id);
                let mut node = div()
                    .id(SharedString::from(format!("skin-knob-{}", item.id)))
                    .absolute()
                    .left(px(rect[0]))
                    .top(px(rect[1]))
                    .w(px(rect[2]))
                    .h(px(rect[3]))
                    .rounded_full()
                    .cursor(CursorStyle::ResizeUpDown)
                    .when(inactive, |el| el.opacity(0.45))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            if !inactive {
                                this.focus_knob(
                                    &focus_id,
                                    rect,
                                    &focus_bind,
                                    focus_max_bind.as_deref(),
                                    &focus_action,
                                    window,
                                    cx,
                                );
                                this.begin_knob_drag(
                                    drag_id.clone(),
                                    rect,
                                    drag_bind.clone(),
                                    drag_max_bind.clone(),
                                    drag_action.clone(),
                                    event.position.y.as_f32(),
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                        if inactive {
                            return;
                        }
                        // Windows reports one wheel notch as three lines; the
                        // web runtime gets ~100px per notch, so one notch == 1%.
                        let delta_y = match event.delta {
                            ScrollDelta::Lines(delta) => delta.y * (100.0 / 3.0),
                            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
                        };
                        this.knob_wheel(
                            &wheel_id,
                            rect,
                            &wheel_bind,
                            wheel_max_bind.as_deref(),
                            &wheel_action,
                            delta_y,
                            window,
                            cx,
                        );
                    }));
                // All knobs share one focus handle; the listener nudges the
                // knob remembered by `focus_knob` (the last clicked one), so
                // every knob of a multi-knob skin responds to the arrow keys.
                node = node.track_focus(&self.knob_focus).on_key_down(cx.listener(
                    |this, event: &KeyDownEvent, window, cx| {
                        let direction = match event.keystroke.key.as_str() {
                            "up" | "right" => 1.0_f32,
                            "down" | "left" => -1.0_f32,
                            _ => return,
                        };
                        cx.stop_propagation();
                        this.nudge_knob_keyboard(
                            direction,
                            event.keystroke.modifiers.shift,
                            window,
                            cx,
                        );
                    },
                ));
                if let Some(image) = track_image {
                    node = node.child(
                        img(image)
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    );
                }
                node = node.child(canvas_shapes(arcs));
                if let Some(image) = cap_image {
                    let unit = size / 100.0;
                    let diameter = cap_radius * 2.0 * unit;
                    node = node.child(
                        div()
                            .absolute()
                            .left(px(rect[2] / 2.0 - diameter / 2.0))
                            .top(px(rect[3] / 2.0 - diameter / 2.0))
                            .w(px(diameter))
                            .h(px(diameter))
                            .child(
                                img(image)
                                    .size_full()
                                    .rounded(px(diameter / 2.0))
                                    .object_fit(ObjectFit::Cover),
                            ),
                    );
                }
                node = node.child(canvas_shapes(indicator));
                if focused {
                    node = node.child(
                        div()
                            .absolute()
                            .inset(px(-2.))
                            .rounded(px(8.))
                            .border_2()
                            .border_color(c(p.accent)),
                    );
                }
                // Floating value bubble (drag / wheel / arrow keys), anchored
                // above the knob (below when the knob sits near the top edge)
                // and clamped to the skin width so it never leaves the stage.
                if let Some(tooltip) = self
                    .knob_tooltip
                    .as_ref()
                    .filter(|tooltip| tooltip.id == item.id)
                {
                    let bubble_w = ((tooltip.text.chars().count() as f32 * 7.5) + 22.0).max(44.0);
                    let skin_w = skin.size.width.max(1.0);
                    let bubble_left = (tooltip.rect[0] + tooltip.rect[2] / 2.0 - bubble_w / 2.0)
                        .clamp(4.0, (skin_w - bubble_w - 4.0).max(4.0))
                        - rect[0];
                    let bubble_top = if tooltip.rect[1] >= 34.0 {
                        -30.0
                    } else {
                        rect[3] + 8.0
                    };
                    node = node.child(
                        div()
                            .id("skin-knob-tooltip")
                            .absolute()
                            .left(px(bubble_left))
                            .top(px(bubble_top))
                            .w(px(bubble_w))
                            .h(px(22.))
                            .rounded(px(6.))
                            .bg(c(p.panel_alt))
                            .border_1()
                            .border_color(c(p.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font(palette_mono_font(&p))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(tooltip.text.clone()),
                    );
                }
                Some(node.into_any_element())
            }
            Element::VuMeter(item) => {
                let rect = item.rect;
                if !skin_has_spectrum(&skin.elements) {
                    if let Some(overlay) = self.analog_vu_overlay(rect, cx) {
                        return Some(overlay);
                    }
                }
                let segments = item.segments.unwrap_or(12).clamp(4, 32) as usize;
                let channels = match item.channels.unwrap_or(MeterChannels::Stereo) {
                    MeterChannels::Mono => 1usize,
                    MeterChannels::Stereo => 2usize,
                };
                let horizontal = item.orientation.unwrap_or(MeterOrientation::Horizontal)
                    != MeterOrientation::Vertical;
                let style = item.style.as_ref();
                let low = resolve_color(
                    skin,
                    style.and_then(|style| style.low_color.as_deref()),
                    parse_css_color("#56d98b").unwrap_or(c(p.accent)),
                );
                let mid = resolve_color(
                    skin,
                    style.and_then(|style| style.mid_color.as_deref()),
                    parse_css_color("#ffd166").unwrap_or(c(p.accent_alt)),
                );
                let high = resolve_color(
                    skin,
                    style.and_then(|style| style.high_color.as_deref()),
                    parse_css_color("#ff5c5c").unwrap_or(c(p.accent_alt)),
                );
                let off = resolve_color(
                    skin,
                    style.and_then(|style| style.off_color.as_deref()),
                    Hsla::from(rgb(0xffffff)).opacity(0.10),
                );
                let peak_color = resolve_color(
                    skin,
                    style.and_then(|style| style.peak_color.as_deref()),
                    high,
                );
                let gap = style.and_then(|style| style.gap).unwrap_or(2.0).max(0.0);
                let peak_hold = style.and_then(|style| style.peak_hold).unwrap_or(true);
                let playing = self.state.status == PlaybackStatus::Playing;
                let (levels, peaks) = if channels == 1 {
                    let shown = ((self.vu_shown[0] + self.vu_shown[1]) * 0.5).clamp(0.0, 1.0);
                    let peak = ((self.vu_peak[0] + self.vu_peak[1]) * 0.5).clamp(0.0, 1.0);
                    ([shown, shown], [peak, peak])
                } else {
                    (
                        [
                            self.vu_shown[0].clamp(0.0, 1.0),
                            self.vu_shown[1].clamp(0.0, 1.0),
                        ],
                        [
                            self.vu_peak[0].clamp(0.0, 1.0),
                            self.vu_peak[1].clamp(0.0, 1.0),
                        ],
                    )
                };
                let low_cut = (segments as f32 * 0.6).ceil() as usize;
                let high_cut = (segments as f32 * 0.85).ceil() as usize;
                let color_for = |index: usize| {
                    if index < low_cut {
                        low
                    } else if index < high_cut {
                        mid
                    } else {
                        high
                    }
                };
                let segment_color = |channel: usize, index: usize| -> Hsla {
                    let lit = ((levels[channel] * segments as f32).round() as usize).min(segments);
                    let peak_index = ((peaks[channel] * segments as f32).ceil() as usize)
                        .saturating_sub(1)
                        .min(segments - 1);
                    if index < lit {
                        color_for(index)
                    } else if peak_hold && playing && peaks[channel] > 0.01 && index == peak_index {
                        peak_color
                    } else {
                        off
                    }
                };
                let mut rows: Vec<AnyElement> = Vec::new();
                if horizontal {
                    let row_height =
                        ((rect[3] - gap * (channels as f32 - 1.0)) / channels as f32).max(1.0);
                    let segment_width =
                        ((rect[2] - gap * (segments as f32 - 1.0)) / segments as f32).max(1.0);
                    let radius = (segment_width.min(row_height) * 0.24).min(2.5);
                    for channel in 0..channels {
                        let cells: Vec<AnyElement> = (0..segments)
                            .map(|index| {
                                div()
                                    .flex_1()
                                    .h_full()
                                    .rounded(px(radius))
                                    .bg(segment_color(channel, index))
                                    .into_any_element()
                            })
                            .collect();
                        rows.push(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(gap))
                                .flex_1()
                                .min_h(px(0.))
                                .children(cells)
                                .into_any_element(),
                        );
                    }
                    Some(
                        div()
                            .absolute()
                            .left(px(rect[0]))
                            .top(px(rect[1]))
                            .w(px(rect[2]))
                            .h(px(rect[3]))
                            .flex()
                            .flex_col()
                            .gap(px(gap))
                            .children(rows)
                            .into_any_element(),
                    )
                } else {
                    let column_width =
                        ((rect[2] - gap * (channels as f32 - 1.0)) / channels as f32).max(1.0);
                    let segment_height =
                        ((rect[3] - gap * (segments as f32 - 1.0)) / segments as f32).max(1.0);
                    let radius = (column_width.min(segment_height) * 0.24).min(2.5);
                    let mut columns: Vec<AnyElement> = Vec::new();
                    for channel in 0..channels {
                        let cells: Vec<AnyElement> = (0..segments)
                            .map(|row| {
                                let index = segments - 1 - row;
                                div()
                                    .w_full()
                                    .flex_1()
                                    .rounded(px(radius))
                                    .bg(segment_color(channel, index))
                                    .into_any_element()
                            })
                            .collect();
                        columns.push(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(gap))
                                .flex_1()
                                .min_w(px(0.))
                                .children(cells)
                                .into_any_element(),
                        );
                    }
                    Some(
                        div()
                            .absolute()
                            .left(px(rect[0]))
                            .top(px(rect[1]))
                            .w(px(rect[2]))
                            .h(px(rect[3]))
                            .flex()
                            .flex_row()
                            .gap(px(gap))
                            .children(columns)
                            .into_any_element(),
                    )
                }
            }
            Element::Animator(item) => {
                let rect = item.rect;
                // The editor preview draws its own draft resources; the live
                // player uses the active skin.
                let image = self
                    .editor
                    .as_ref()
                    .map(|editor| &editor.preview_skin)
                    .or(self.skin.as_ref())
                    .and_then(|loaded| loaded.images.get(&item.resource).cloned())?;
                let frames = item.frames.clamp(2, 64);
                // Frame comes from the per-element clock maintained each tick
                // by `update_animator_clocks` (0 while inactive or before the
                // first tick of a new skin).
                let frame = self
                    .animator_clocks
                    .get(&item.id)
                    .map(|clock| clock.frame)
                    .unwrap_or(0)
                    .min(frames - 1);
                let strip_width = rect[2] * frames as f32;
                let left = -(frame as f32) * rect[2];
                Some(
                    div()
                        .absolute()
                        .left(px(rect[0]))
                        .top(px(rect[1]))
                        .w(px(rect[2]))
                        .h(px(rect[3]))
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .left(px(left))
                                .top(px(0.))
                                .w(px(strip_width))
                                .h(px(rect[3]))
                                .child(img(image).size_full().object_fit(ObjectFit::Fill)),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn adjust_plugin_param(
        &mut self,
        plugin_id: &str,
        param_id: &str,
        direction: f32,
        cx: &mut Context<Self>,
    ) {
        let Some((value, min, max, step)) = self
            .state
            .plugins
            .iter()
            .find(|plugin| plugin.id == plugin_id)
            .and_then(|plugin| plugin.params.iter().find(|param| param.id == param_id))
            .map(|param| {
                let step = if param.step.is_finite() && param.step > 0.0 {
                    param.step
                } else {
                    ((param.max - param.min) / 100.0).max(0.01)
                };
                (param.value, param.min, param.max, step)
            })
        else {
            return;
        };
        let next = (value + direction * step).clamp(min, max);
        self.set_plugin_param_value(plugin_id, param_id, next, cx);
    }

    fn reset_plugin_param(&mut self, plugin_id: &str, param_id: &str, cx: &mut Context<Self>) {
        let Some(default) = self
            .state
            .plugins
            .iter()
            .find(|plugin| plugin.id == plugin_id)
            .and_then(|plugin| plugin.params.iter().find(|param| param.id == param_id))
            .map(|param| param.default)
        else {
            return;
        };
        self.set_plugin_param_value(plugin_id, param_id, default, cx);
    }

    fn set_plugin_param_value(
        &mut self,
        plugin_id: &str,
        param_id: &str,
        value: f32,
        cx: &mut Context<Self>,
    ) {
        match self.core.set_plugin_param(plugin_id, param_id, value) {
            Ok(()) => {
                self.state = self.core.state();
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn toggle_plugin(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        match self.core.set_plugin_enabled(id, enabled) {
            Ok(()) => {
                self.state = self.core.state();
                self.notice = Some(format!(
                    "플러그인 {}: {}",
                    id,
                    if enabled { "사용" } else { "사용 안 함" }
                ));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn folder_groups(&self) -> Vec<(String, String, Vec<Track>)> {
        let terms: Vec<String> = self
            .search_query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        let mut groups: Vec<(String, String, Vec<Track>)> = Vec::new();
        for track in &self.state.library_tracks {
            if !terms.is_empty() {
                let haystack = format!(
                    "{}\n{}\n{}\n{}\n{}\n{}",
                    track.title,
                    track.artist.clone().unwrap_or_default(),
                    track.album.clone().unwrap_or_default(),
                    track.file_name,
                    track.relative_path,
                    track.folder_label
                )
                .to_lowercase();
                if !terms.iter().all(|term| haystack.contains(term)) {
                    continue;
                }
            }
            let label = if track.folder_label == "." {
                leaf_name(&track.folder_key)
            } else {
                track.folder_label.clone()
            };
            match groups
                .iter_mut()
                .find(|(key, _, _)| *key == track.folder_key)
            {
                Some((_, _, items)) => items.push(track.clone()),
                None => groups.push((track.folder_key.clone(), label, vec![track.clone()])),
            }
        }
        let order: Vec<String> = self
            .state
            .library_folder_order
            .iter()
            .map(|key| key.to_lowercase())
            .collect();
        groups.sort_by_key(|(key, _, _)| {
            order
                .iter()
                .position(|ordered| ordered == &key.to_lowercase())
                .unwrap_or(usize::MAX)
        });
        groups
    }

    fn library_folder_count(&self) -> usize {
        let mut keys: Vec<&str> = self
            .state
            .library_tracks
            .iter()
            .map(|track| track.folder_key.as_str())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys.len()
    }
}

/// Whether GPUI's text system can resolve `family` (an installed system font
/// or a theme bundle font registered with `add_fonts`). The comparison with
/// an impossible family name keeps the probe honest on stub text systems,
/// which resolve every family to the same fallback font.
/// Builds the GPUI font for a resolved primary family with the remaining
/// requested stack entries as per-glyph fallbacks (`FontFallbacks`, DirectWrite
/// `SetFontFallback` mappings; DirectWrite skips names that are not installed
/// system fonts and then appends its system fallbacks).
fn palette_fallbacks(stack: &[&'static str], primary: &str) -> Option<gpui_kit::FontFallbacks> {
    let fallbacks: Vec<String> = stack
        .iter()
        .filter(|family| !family.eq_ignore_ascii_case(primary))
        .map(|family| family.to_string())
        .collect();
    (!fallbacks.is_empty()).then(|| gpui_kit::FontFallbacks::from_fonts(fallbacks))
}

/// Root UI font for a palette: resolved primary family + fallback stack.
fn palette_ui_font(palette: &Palette) -> gpui_kit::Font {
    let family = if palette.font_ui.is_empty() {
        "Segoe UI"
    } else {
        palette.font_ui
    };
    gpui_kit::Font {
        family: family.into(),
        features: Default::default(),
        fallbacks: palette_fallbacks(palette.font_ui_stack, family),
        weight: FontWeight::default(),
        style: Default::default(),
    }
}

/// Mono label font for a palette: resolved monospace primary + fallback stack.
fn palette_mono_font(palette: &Palette) -> gpui_kit::Font {
    let family = if palette.font_mono.is_empty() {
        "Cascadia Mono"
    } else {
        palette.font_mono
    };
    gpui_kit::Font {
        family: family.into(),
        features: Default::default(),
        fallbacks: palette_fallbacks(palette.font_mono_stack, family),
        weight: FontWeight::default(),
        style: Default::default(),
    }
}

fn font_family_available(cx: &App, family: &str) -> bool {
    let text_system = cx.text_system();
    text_system.resolve_font(&font(family)) != text_system.resolve_font(&font(MISSING_FONT_PROBE))
}

/// Rewrites each palette's `font_ui` / `font_mono` to the first family of its
/// requested stack that this machine can render (built-in defaults when none
/// is available). Requested stacks stay on the palette for export.
fn resolve_theme_fonts(cx: &App, themes: &mut [Palette]) {
    for theme in themes.iter_mut() {
        *theme = resolve_palette_fonts(theme, |family| font_family_available(cx, family));
    }
}

/// Registers `<themes>/<id>/fonts/*.ttf|*.otf|*.woff2|*.woff` of every user
/// theme with GPUI's text system (`TextSystem::add_fonts`, one file at a time;
/// WOFF2/WOFF bundles are decoded to SFNT before `add_fonts`). Returns
/// the number of newly registered files, the bundled-font count per theme id
/// and warnings for broken bundles or fonts the text system rejected.
fn register_theme_bundle_fonts(
    cx: &App,
    themes: &[Palette],
    themes_dir: &std::path::Path,
    registry: &mut FontBundleRegistry,
) -> (usize, BTreeMap<String, usize>, Vec<String>) {
    let ids: Vec<&str> = themes
        .iter()
        .filter(|theme| !is_builtin_theme(theme.id))
        .map(|theme| theme.id)
        .collect();
    font_bundles::register_bundled_fonts(themes_dir, &ids, registry, |bytes| {
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Owned(bytes)])
            .map_err(|error| error.to_string())
    })
}

impl Render for MomsoryApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *self.palette();
        let content = match self.view {
            MarketView::Player => self.render_player(window, cx).into_any_element(),
            MarketView::Themes => self.render_themes(cx).into_any_element(),
            MarketView::Plugins => self.render_plugins(cx).into_any_element(),
            MarketView::Editor => self.render_editor(window, cx).into_any_element(),
        };
        // The Player view renders its own layout tree (library / player /
        // playlist in any preset arrangement); the Theme Gallery and Plugin
        // Market keep a single sidebar + content split, but follow the
        // layout's library placement (left/right, hidden, width) so the
        // sidebar does not jump sides when leaving the Player view. Skin Maker
        // is full-window and has no sidebar.
        let sidebar = if self.view == MarketView::Player
            || self.library_hidden
            || self.view == MarketView::Editor
        {
            None
        } else {
            Some(self.render_sidebar(cx).into_any_element())
        };
        let (leading_sidebar, trailing_sidebar) = if self.library_on_right() {
            (None, sidebar)
        } else {
            (sidebar, None)
        };
        v_flex()
            .size_full()
            .relative()
            .bg(c(p.bg))
            .text_color(c(p.text))
            .font(palette_ui_font(&p))
            // Window-level shortcuts (Space play/pause, Ctrl+Q quit) and
            // click-outside blur for text inputs, matching App.svelte's
            // window keydown handler and DOM input blur behaviour.
            .on_key_down(cx.listener(Self::handle_global_key))
            .track_focus(&self.root_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::release_text_input_focus_on_background_click),
            )
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, _cx| {
                    this.note_external_drag(None, event.bounds, event.event.position);
                },
            ))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.finish_external_drop(paths, None, window, cx);
            }))
            .child(
                TitleBar::new().child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Icon::new(IconName::Music)
                                .size(px(14.))
                                .text_color(c(p.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.text))
                                .child("momsory · GPUI native prototype"),
                        )
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(999.))
                                .bg(c(p.panel_alt))
                                .border_1()
                                .border_color(c(p.border))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("no WebView2"),
                        ),
                ),
            )
            .when(self.state.scanning, |el| {
                el.child(self.render_scan_banner(cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .items_start()
                    .when_some(leading_sidebar, |el, sidebar| el.child(sidebar))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .relative()
                            .child(content)
                            .when_some(self.notice.clone(), |el, notice| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(0.))
                                        .right(px(0.))
                                        .bottom(px(14.))
                                        .flex()
                                        .justify_center()
                                        .child(
                                            div()
                                                .px(px(14.))
                                                .py(px(7.))
                                                .rounded(px(10.))
                                                .bg(c(p.panel_alt))
                                                .border_1()
                                                .border_color(c(p.accent))
                                                .text_size(px(11.5))
                                                .text_color(c(p.text))
                                                .child(notice),
                                        ),
                                )
                            }),
                    )
                    .when_some(trailing_sidebar, |el, sidebar| el.child(sidebar)),
            )
            .when(self.options_open, |el| el.child(self.render_options(cx)))
            .when(self.file_drag_active, |el| {
                el.child(self.render_file_drag_overlay())
            })
            .when(self.sidebar_resize.is_some(), |el| {
                el.child(
                    div()
                        .id("sidebar-resize-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ResizeColumn)
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                            this.update_sidebar_resize(event.position.x.as_f32(), cx);
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                                this.finish_sidebar_resize(cx);
                            }),
                        ),
                )
            })
            .when(self.knob_drag.is_some(), |el| {
                el.child(
                    div()
                        .id("knob-drag-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                            this.update_knob_drag(event.position.y.as_f32(), window, cx);
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _event: &MouseUpEvent, window, cx| {
                                this.finish_knob_drag(window, cx);
                            }),
                        ),
                )
            })
            .when(self.editor_canvas_drag.is_some(), |el| {
                el.child(
                    div()
                        .id("editor-drag-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::OpenHand)
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                            this.update_editor_drag(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                cx,
                            );
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _event: &MouseUpEvent, window, cx| {
                                this.finish_editor_drag(window, cx);
                            }),
                        ),
                )
            })
            .when(self.editor_pan_drag.is_some(), |el| {
                el.child(
                    div()
                        .id("editor-pan-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ClosedHand)
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                            this.update_editor_pan(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                cx,
                            );
                        }))
                        .on_mouse_up(
                            MouseButton::Middle,
                            cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                                this.finish_editor_pan(cx);
                            }),
                        ),
                )
            })
            .when(self.track_menu.is_some(), |el| {
                el.child(self.render_track_menu(window, cx))
            })
            .when(self.vu_menu.is_some() && self.vu_analog.is_some(), |el| {
                el.child(self.render_vu_menu(window, cx))
            })
            .when(self.layout_menu_open, |el| {
                el.child(self.render_layout_menu(window, cx))
            })
            .when(self.pending_delete.is_some(), |el| {
                el.child(self.render_confirm_delete(cx))
            })
    }
}

impl MomsoryApp {
    /// True when the layout puts the library sidebar to the right of the
    /// content (splitter on the sidebar's left edge). Applies to the Player
    /// layout tree and to the Theme Gallery / Plugin Market sidebar+content
    /// split; Skin Maker is full-window and has no sidebar.
    fn library_on_right(&self) -> bool {
        non_player_sidebar_on_right(self.view, &self.state.layout.root)
    }

    /// Current library sidebar width in px: 0 while hidden or in Skin Maker,
    /// otherwise `AppCore::library_width` (default 310, persisted, clamped
    /// 220..560) or the live width of an in-progress splitter drag.
    fn sidebar_width(&self) -> f32 {
        if self.library_hidden || self.view == MarketView::Editor {
            return 0.0;
        }
        self.sidebar_resize
            .as_ref()
            .map(|resize| resize.width)
            .unwrap_or(self.state.library_width)
            .clamp(app_core::MIN_LIBRARY_WIDTH, app_core::MAX_LIBRARY_WIDTH)
    }

    /// Horizontal room available to the player skin/card for the current
    /// layout: full width when the layout puts the player in the root column
    /// (`player-top*` / `player-bottom*`) or the library is hidden, otherwise
    /// the window minus the sidebar and the 14 px stage padding on both sides.
    fn player_stage_width(&self, viewport_width: f32) -> f32 {
        let full_width = layout_player_full_width(&self.state.layout.root) || self.library_hidden;
        let sidebar = if full_width {
            0.0
        } else {
            self.sidebar_width()
        };
        (viewport_width - sidebar - 28.0).max(560.0)
    }

    /// Width available to the playlist panel (library and playlist always
    /// share the window width in every preset, either side by side or as a
    /// column next to the library).
    fn queue_panel_width(&self, viewport_width: f32) -> f32 {
        let sidebar = if self.library_hidden {
            0.0
        } else {
            self.sidebar_width()
        };
        (viewport_width - sidebar - 28.0).max(560.0)
    }

    fn start_sidebar_resize(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let width = self.sidebar_width();
        if width <= 0.0 {
            return;
        }
        let sign = if self.library_on_right() { -1.0 } else { 1.0 };
        self.sidebar_resize = Some(SidebarResize {
            start_x: mouse_x,
            start_width: width,
            width,
            sign,
        });
        cx.notify();
    }

    fn update_sidebar_resize(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let Some(resize) = self.sidebar_resize.as_mut() else {
            return;
        };
        let width = clamped_sidebar_width(resize.start_width, resize.start_x, mouse_x, resize.sign);
        if (resize.width - width).abs() > f32::EPSILON {
            resize.width = width;
            cx.notify();
        }
    }

    fn finish_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        let Some(resize) = self.sidebar_resize.take() else {
            return;
        };
        match self.core.set_library_width(resize.width) {
            Ok(()) => {
                self.state = self.core.state();
            }
            Err(error) => {
                self.notice = Some(format!("라이브러리 너비 저장 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// Double-click on the sidebar splitter restores the 310 px default width
    /// (persisted through `AppCore::set_library_width`).
    fn reset_sidebar_width(&mut self, cx: &mut Context<Self>) {
        self.sidebar_resize = None;
        match self.core.set_library_width(app_core::DEFAULT_LIBRARY_WIDTH) {
            Ok(()) => {
                self.state = self.core.state();
                self.notice = Some("라이브러리 너비 초기화: 310px".to_string());
            }
            Err(error) => {
                self.notice = Some(format!("라이브러리 너비 초기화 실패: {error}"));
            }
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let groups = self.folder_groups();
        let folder_count = self.library_folder_count();
        let track_count = self.state.library_tracks.len();
        let group_count = groups.len();
        let shown_tracks: usize = groups.iter().map(|(_, _, items)| items.len()).sum();
        let searching = !self.search_query.trim().is_empty();
        let current_path = self
            .state
            .current_track
            .as_ref()
            .map(|track| track.path.to_lowercase());
        let view = self.state.library_view;
        let skin_name = self
            .state
            .skins
            .iter()
            .find(|skin| skin.id == self.state.active_skin)
            .map(|skin| format!("{} · {}", skin.name, skin.id))
            .unwrap_or_else(|| self.state.active_skin.clone());

        let content: AnyElement = if self.state.library_tracks.is_empty() {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .p(px(14.))
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(p.text))
                        .child("라이브러리가 비어 있습니다"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(p.muted))
                        .child("실행 파일에 음악 폴더를 인자로 넘기면 라이브러리를 스캔합니다."),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(c(p.cover_bg))
                        .font(palette_mono_font(&p))
                        .text_size(px(10.5))
                        .text_color(c(p.accent))
                        .child("momsory-gpui.exe \"C:\\Music\""),
                )
                .into_any_element()
        } else if groups.is_empty() {
            div()
                .flex_1()
                .min_h(px(0.))
                .p(px(14.))
                .text_size(px(12.))
                .text_color(c(p.muted))
                .child(format!(
                    "“{}” 검색 결과가 없습니다.",
                    self.search_query.trim()
                ))
                .into_any_element()
        } else {
            match view {
                LibraryView::List => {
                    self.library_list_view(&groups, searching, current_path.as_deref(), cx)
                }
                LibraryView::Grid => self.library_grid_view(&groups, current_path.as_deref(), cx),
                LibraryView::ThumbnailTracks => {
                    self.library_thumb_view(&groups, searching, current_path.as_deref(), cx)
                }
            }
        };

        let counts = if searching {
            format!("{}/{}곡 · {}폴더", shown_tracks, track_count, group_count)
        } else {
            format!("{folder_count}폴더 · {track_count}곡")
        };

        let on_right = self.library_on_right();
        v_flex()
            .relative()
            .w(px(self.sidebar_width()))
            .h_full()
            .flex_none()
            .bg(c(p.panel))
            .when(on_right, |el| el.border_l_1())
            .when(!on_right, |el| el.border_r_1())
            .border_color(c(p.border))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, _cx| {
                    this.note_external_drag(
                        Some(DropPane::Library),
                        event.bounds,
                        event.event.position,
                    );
                },
            ))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.finish_external_drop(paths, Some(DropPane::Library), window, cx);
            }))
            .child(
                h_flex()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(8.))
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .size(px(34.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(c(p.accent))
                            .child(
                                Icon::new(IconName::Music)
                                    .size(px(18.))
                                    .text_color(c(p.cover_bg)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("momsory"),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.dim))
                                    .child("GPUI · NATIVE PLAYER"),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px(px(12.))
                    .pb(px(6.))
                    .gap(px(5.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("LIBRARY"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(counts),
                    )
                    .child(self.library_view_button(
                        LibraryView::List,
                        IconName::List,
                        "리스트형",
                        view,
                        cx,
                    ))
                    .child(self.library_view_button(
                        LibraryView::Grid,
                        IconName::LayoutGrid,
                        "섬네일 그리드",
                        view,
                        cx,
                    ))
                    .when(view == LibraryView::Grid, |el| {
                        el.child(self.library_grid_mode_button(cx))
                    })
                    .child(self.library_view_button(
                        LibraryView::ThumbnailTracks,
                        IconName::GalleryThumbnails,
                        "섬네일 트랙",
                        view,
                        cx,
                    )),
            )
            .child(
                div()
                    .px(px(10.))
                    .pb(px(8.))
                    .child(Input::new(&self.search).cleanable(true)),
            )
            .child(content)
            .child(
                v_flex()
                    .flex_none()
                    .gap(px(2.))
                    .p(px(8.))
                    .border_t_1()
                    .border_color(c(p.border_soft))
                    .child(
                        div()
                            .id("skin-cycle")
                            .px(px(10.))
                            .py(px(7.))
                            .mb(px(4.))
                            .rounded(px(8.))
                            .bg(c(p.cover_bg))
                            .border_1()
                            .border_color(c(p.border_soft))
                            .cursor_pointer()
                            .hover(|style| style.border_color(c(p.accent)))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.cycle_skin(window, cx);
                            }))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::Palette)
                                            .size(px(14.))
                                            .text_color(c(p.accent)),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .gap(px(1.))
                                            .child(
                                                div()
                                                    .text_size(px(9.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(p.dim))
                                                    .child("SKIN · 클릭하여 변경"),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(p.text))
                                                    .child(skin_name),
                                            ),
                                    )
                                    .child(
                                        Icon::new(IconName::RefreshCw)
                                            .size(px(12.))
                                            .text_color(c(p.dim)),
                                    ),
                            ),
                    )
                    .child(self.nav_item(MarketView::Player, IconName::Music, "Player", cx))
                    .child(self.nav_item(
                        MarketView::Themes,
                        IconName::Palette,
                        "Theme Gallery",
                        cx,
                    ))
                    .child(self.nav_item(
                        MarketView::Plugins,
                        IconName::Puzzle,
                        "Plugin Market",
                        cx,
                    ))
                    .child(self.nav_item(
                        MarketView::Editor,
                        IconName::Paintbrush,
                        "Skin Maker",
                        cx,
                    ))
                    .child(self.options_nav_item(cx)),
            )
            .child(
                div()
                    .id("sidebar-resize-handle")
                    .absolute()
                    .top(px(0.))
                    .when(on_right, |el| el.left(px(-4.)))
                    .when(!on_right, |el| el.right(px(-4.)))
                    .w(px(8.))
                    .h_full()
                    .occlude()
                    .cursor(CursorStyle::ResizeColumn)
                    .hover(|style| style.bg(c(p.accent).opacity(0.35)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                this.reset_sidebar_width(cx);
                            } else {
                                this.start_sidebar_resize(event.position.x.as_f32(), cx);
                            }
                        }),
                    ),
            )
    }

    fn library_view_button(
        &self,
        target: LibraryView,
        icon: IconName,
        label: &'static str,
        current: LibraryView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let active = target == current;
        div()
            .id(SharedString::from(format!("lib-view-{label}")))
            .size(px(23.))
            .flex_none()
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.set_library_view(target, cx);
            }))
            .child(Icon::new(icon).size(px(14.)).text_color(if active {
                c(p.accent)
            } else {
                c(p.muted)
            }))
            .into_any_element()
    }

    fn folder_is_current(tracks: &[Track], current_path: Option<&str>) -> bool {
        current_path.is_some_and(|current| {
            tracks
                .iter()
                .any(|track| track.path.to_lowercase() == current)
        })
    }

    fn library_track_row(
        &self,
        row_id: usize,
        track: &Track,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Library)
            .clone();
        let track_color = parse_css_color(&look.track_color).unwrap_or(c(p.text));
        let track_size = look.track_size;
        let path = track.path.clone();
        let drag_path = track.path.clone();
        let drag_label = track.title.clone();
        let time = format_time(track.duration_ms);
        let menu_track = track.clone();
        let (custom_bg, dark_ink) = self.track_row_custom(&track.id, active);
        let has_custom_bg = custom_bg.is_some();
        let track_color = if dark_ink { c(0x18202a) } else { track_color };
        let ink_muted = if dark_ink { c(0x2c3542) } else { c(p.muted) };
        let ink_dim = if dark_ink { c(0x3d4755) } else { c(p.dim) };
        let drop_bg = c(p.accent).opacity(0.16);
        let drop_path = track.path.clone();
        let drop_folder = track.folder_key.clone();
        let drop_folder_over = track.folder_key.clone();
        let grip_id = format!("lib-track-grip-{row_id}");
        h_flex()
            .id(SharedString::from(format!("lib-track-{row_id}")))
            .mx(px(2.))
            .px(px(8.))
            .py(px(5.))
            .gap(px(8.))
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active && !has_custom_bg, |el| {
                el.hover(|style| style.bg(c(p.panel_alt)))
            })
            .when_some(custom_bg, |el, bg| el.bg(bg))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.play_library_path(&path, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_track_menu(
                        &menu_track,
                        TrackMenuSource::Library,
                        None,
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        window,
                        cx,
                    );
                }),
            )
            .on_drag(
                LibraryDrag {
                    paths: vec![drag_path],
                    label: drag_label,
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("+ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .on_drop::<LibraryTrackReorderDrag>(cx.listener(
                move |this, drag: &LibraryTrackReorderDrag, window, cx| {
                    this.move_library_track(drag, &drop_path, &drop_folder, window, cx);
                },
            ))
            .drag_over::<LibraryTrackReorderDrag>(move |style, drag, _window, _cx| {
                if drag.folder_key.eq_ignore_ascii_case(&drop_folder_over) {
                    style.bg(drop_bg)
                } else {
                    style
                }
            })
            .child(
                div()
                    .w(px(15.))
                    .flex_none()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(ink_dim)
                    .child(if active { "▶" } else { "♪" }),
            )
            .child(
                div().flex_1().min_w(px(0.)).child(
                    v_flex()
                        .gap(px(1.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(track_size))
                                .text_color(if active { c(p.accent) } else { track_color })
                                .child(track.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px((track_size - 2.0).max(8.0)))
                                .text_color(ink_muted)
                                .child(
                                    track
                                        .artist
                                        .clone()
                                        .unwrap_or_else(|| "알 수 없는 아티스트".to_string()),
                                ),
                        ),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(ink_dim)
                    .child(time),
            )
            .child(self.library_track_grip(grip_id, track, cx))
            .into_any_element()
    }

    fn library_folder_order_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for track in &self.state.library_tracks {
            if !keys
                .iter()
                .any(|key| key.eq_ignore_ascii_case(&track.folder_key))
            {
                keys.push(track.folder_key.clone());
            }
        }
        let order: Vec<String> = self
            .state
            .library_folder_order
            .iter()
            .map(|key| key.to_lowercase())
            .collect();
        keys.sort_by_key(|key| {
            order
                .iter()
                .position(|ordered| ordered == &key.to_lowercase())
                .unwrap_or(usize::MAX)
        });
        keys
    }

    fn move_library_folder(
        &mut self,
        folder_key: &str,
        target_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.library_folder_order_keys();
        let Some(next) = reorder_folder_order(&order, folder_key, target_key) else {
            return;
        };
        match self.core.set_library_folder_order(next) {
            Ok(()) => self.after_core_change(window, cx),
            Err(error) => {
                self.notice = Some(format!("폴더 순서 변경 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn library_track_grip(
        &self,
        grip_id: String,
        track: &Track,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        div()
            .id(SharedString::from(grip_id))
            .size(px(16.))
            .h(px(18.))
            .flex_none()
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::OpenHand)
            .hover(|style| style.bg(c(p.cover_bg)))
            .on_click(
                cx.listener(|_this: &mut Self, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_drag(
                LibraryTrackReorderDrag {
                    path: track.path.clone(),
                    folder_key: track.folder_key.clone(),
                    label: track.title.clone(),
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("↕ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .child(
                Icon::new(IconName::GripVertical)
                    .size(px(11.))
                    .text_color(c(p.dim)),
            )
            .into_any_element()
    }

    fn move_library_track(
        &mut self,
        drag: &LibraryTrackReorderDrag,
        target_path: &str,
        target_folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !drag.folder_key.eq_ignore_ascii_case(target_folder) {
            return;
        }
        let order: Vec<String> = self
            .state
            .library_tracks
            .iter()
            .map(|track| track.path.clone())
            .collect();
        let Some(next) = reorder_path_order(&order, &drag.path, target_path) else {
            return;
        };
        match self.core.set_library_track_order(next) {
            Ok(()) => {
                self.notice = Some(format!("트랙 순서 변경: {}", drag.label));
                self.sync_from_state(window, cx);
            }
            Err(error) => self.notice = Some(format!("트랙 순서 변경 실패: {error}")),
        }
        cx.notify();
    }

    fn overwrite_smart_playlist(&mut self, name: &str, cx: &mut Context<Self>) {
        let query = self.queue_query.trim().to_string();
        match self.core.save_smart_playlist(name, &query) {
            Ok(_) => {
                self.state = self.core.state();
                self.notice = Some(format!("스마트 재생목록 덮어씀: {name} ← {query}"));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn library_folder_grip(&self, key: &str, label: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        div()
            .id(SharedString::from(format!("lib-folder-grip-{key}")))
            .size(px(18.))
            .flex_none()
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::OpenHand)
            .hover(|style| style.bg(c(p.cover_bg)))
            .on_click(
                cx.listener(|_this: &mut Self, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_drag(
                LibraryFolderDrag {
                    key: key.to_string(),
                    label: label.to_string(),
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("▸ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .child(
                Icon::new(IconName::GripVertical)
                    .size(px(12.))
                    .text_color(c(p.dim)),
            )
            .into_any_element()
    }

    fn library_list_view(
        &self,
        groups: &[(String, String, Vec<Track>)],
        searching: bool,
        current_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Library)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut row_id = 0usize;
        for (key, label, tracks) in groups {
            let count = tracks.len();
            let collapsed = !searching && self.collapsed_library.contains(key);
            let folder_current = Self::folder_is_current(tracks, current_path);
            let key_click = key.clone();
            let key_drop = key.clone();
            let drag_paths: Vec<String> = tracks.iter().map(|track| track.path.clone()).collect();
            let drag_label = format!("{} ({}곡)", label, count);
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("lib-folder-{key}")))
                    .mt(px(4.))
                    .px(px(8.))
                    .py(px(5.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.panel_alt)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.toggle_library_folder(&key_click, cx);
                    }))
                    .on_drag(
                        LibraryDrag {
                            paths: drag_paths,
                            label: drag_label,
                        },
                        move |drag, _position, _window, cx| {
                            cx.new(|_| {
                                DragPreview::new(
                                    format!("+ {}", drag.label),
                                    c(p.panel_alt),
                                    c(p.accent),
                                    c(p.text),
                                )
                            })
                        },
                    )
                    .on_drop::<LibraryFolderDrag>(cx.listener(
                        move |this, drag: &LibraryFolderDrag, window, cx| {
                            this.move_library_folder(&drag.key, &key_drop, window, cx);
                        },
                    ))
                    .drag_over::<LibraryFolderDrag>(move |style, _drag, _window, _cx| {
                        style.bg(drop_bg)
                    })
                    .child(
                        div()
                            .w(px(10.))
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(if collapsed { "▸" } else { "▾" }),
                    )
                    .child(
                        Icon::new(if collapsed {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        })
                        .size(px(12.))
                        .text_color(if folder_current {
                            c(p.accent)
                        } else {
                            c(p.muted)
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(title_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if folder_current {
                                c(p.accent)
                            } else {
                                title_color
                            })
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(format!("{count}곡")),
                    )
                    .child(self.library_folder_grip(key, label, cx))
                    .into_any_element(),
            );
            if collapsed {
                continue;
            }
            for track in tracks {
                row_id += 1;
                let active =
                    current_path.is_some_and(|current| current == track.path.to_lowercase());
                rows.push(self.library_track_row(row_id, track, active, cx));
            }
        }
        div()
            .id("library-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(6.))
            .pb(px(8.))
            .children(rows)
            .into_any_element()
    }

    fn library_grid_view(
        &self,
        groups: &[(String, String, Vec<Track>)],
        current_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Grid view has two tile modes (header `폴더` / `트랙` button): folder
        // cover tiles (default, Tauri parity) or one tile per track.
        if self.library_grid_tracks {
            return self.library_grid_track_view(groups, current_path, cx);
        }
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Library)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let sub_size = (look.track_size - 3.0).max(8.0);
        let tile = (124.0 * (look.thumbnail_scale / 100.0).clamp(0.6, 1.6)).round();
        let drop_bg = c(p.accent).opacity(0.16);
        let mut tiles: Vec<AnyElement> = Vec::new();
        for (key, label, tracks) in groups {
            let cover = tracks.iter().find_map(|track| track.cover_path.clone());
            let image = self.cover_for_path(cover.as_deref());
            let total_ms: u64 = tracks.iter().map(|track| track.duration_ms).sum();
            let folder_current = Self::folder_is_current(tracks, current_path);
            let key_click = key.clone();
            let key_drop = key.clone();
            let drag_paths: Vec<String> = tracks.iter().map(|track| track.path.clone()).collect();
            let drag_label = format!("{} ({}곡)", label, tracks.len());
            let cover_el: AnyElement = match image {
                Some(image) => div()
                    .size_full()
                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
                    .into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(c(p.cover_bg))
                    .child(
                        Icon::new(IconName::Music2)
                            .size(px(28.))
                            .text_color(c(p.dim)),
                    )
                    .into_any_element(),
            };
            tiles.push(
                v_flex()
                    .id(SharedString::from(format!("lib-tile-{key}")))
                    .w(px(tile))
                    .flex_none()
                    .gap(px(4.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_folder(&key_click, window, cx);
                    }))
                    .on_drag(
                        LibraryDrag {
                            paths: drag_paths,
                            label: drag_label,
                        },
                        move |drag, _position, _window, cx| {
                            cx.new(|_| {
                                DragPreview::new(
                                    format!("+ {}", drag.label),
                                    c(p.panel_alt),
                                    c(p.accent),
                                    c(p.text),
                                )
                            })
                        },
                    )
                    .on_drop::<LibraryFolderDrag>(cx.listener(
                        move |this, drag: &LibraryFolderDrag, window, cx| {
                            this.move_library_folder(&drag.key, &key_drop, window, cx);
                        },
                    ))
                    .drag_over::<LibraryFolderDrag>(move |style, _drag, _window, _cx| {
                        style.bg(drop_bg)
                    })
                    .child(
                        div()
                            .relative()
                            .w(px(tile))
                            .h(px(tile))
                            .rounded(px(10.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(if folder_current {
                                c(p.accent)
                            } else {
                                c(p.border)
                            })
                            .hover(|style| style.border_color(c(p.accent)))
                            .child(cover_el)
                            .child(
                                div()
                                    .absolute()
                                    .right(px(6.))
                                    .bottom(px(6.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .bg(c(p.bg).opacity(0.82))
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child(format!("{}곡", tracks.len())),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .right(px(4.))
                                    .top(px(4.))
                                    .child(self.library_folder_grip(key, label, cx)),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(title_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if folder_current {
                                c(p.accent)
                            } else {
                                title_color
                            })
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(sub_size))
                            .text_color(c(p.dim))
                            .child(format!("{} · {}곡", format_time(total_ms), tracks.len())),
                    )
                    .into_any_element(),
            );
        }
        div()
            .id("library-grid-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(8.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .items_start()
                    .children(tiles),
            )
            .into_any_element()
    }

    /// Library grid in track-tile mode: one square tile per track in folder
    /// order (search results show only matching tracks). Click plays the
    /// track, right-click opens the track context menu, the tile body drags
    /// the track (to the playlist), and the ⋮⋮ grip drags it onto another tile
    /// of the same folder to reorder (`AppCore::set_library_track_order`),
    /// like the list and thumbnail-track views.
    fn library_grid_track_view(
        &self,
        groups: &[(String, String, Vec<Track>)],
        current_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Library)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let sub_size = (look.track_size - 2.0).max(8.0);
        let tile = (124.0 * (look.thumbnail_scale / 100.0).clamp(0.6, 1.6)).round();
        let drop_bg = c(p.accent).opacity(0.16);
        let mut tiles: Vec<AnyElement> = Vec::new();
        let mut tile_id = 0usize;
        for (_, folder_label, tracks) in groups {
            for track in tracks {
                tile_id += 1;
                let active =
                    current_path.is_some_and(|current| current == track.path.to_lowercase());
                let image = self.cover_for_path(track.cover_path.as_deref());
                let cover_el: AnyElement = match image {
                    Some(image) => div()
                        .size_full()
                        .child(img(image).size_full().object_fit(ObjectFit::Cover))
                        .into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(c(p.cover_bg))
                        .child(
                            Icon::new(IconName::Music2)
                                .size(px(28.))
                                .text_color(c(p.dim)),
                        )
                        .into_any_element(),
                };
                let path_click = track.path.clone();
                let path_drop = track.path.clone();
                let folder_drop = track.folder_key.clone();
                let folder_over = track.folder_key.clone();
                let drag_path = track.path.clone();
                let drag_label = track.title.clone();
                let menu_track = track.clone();
                let grip_id = format!("lib-grid-track-grip-{tile_id}");
                tiles.push(
                    v_flex()
                        .id(SharedString::from(format!("lib-track-tile-{tile_id}")))
                        .w(px(tile))
                        .flex_none()
                        .gap(px(4.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.play_library_path(&path_click, window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_track_menu(
                                    &menu_track,
                                    TrackMenuSource::Library,
                                    None,
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .on_drag(
                            LibraryDrag {
                                paths: vec![drag_path],
                                label: drag_label,
                            },
                            move |drag, _position, _window, cx| {
                                cx.new(|_| {
                                    DragPreview::new(
                                        format!("+ {}", drag.label),
                                        c(p.panel_alt),
                                        c(p.accent),
                                        c(p.text),
                                    )
                                })
                            },
                        )
                        .on_drop::<LibraryTrackReorderDrag>(cx.listener(
                            move |this, drag: &LibraryTrackReorderDrag, window, cx| {
                                this.move_library_track(drag, &path_drop, &folder_drop, window, cx);
                            },
                        ))
                        .drag_over::<LibraryTrackReorderDrag>(move |style, drag, _window, _cx| {
                            if drag.folder_key.eq_ignore_ascii_case(&folder_over) {
                                style.bg(drop_bg)
                            } else {
                                style
                            }
                        })
                        .child(
                            div()
                                .relative()
                                .w(px(tile))
                                .h(px(tile))
                                .rounded(px(10.))
                                .overflow_hidden()
                                .border_1()
                                .border_color(if active { c(p.accent) } else { c(p.border) })
                                .hover(|style| style.border_color(c(p.accent)))
                                .child(cover_el)
                                .when(active, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left(px(6.))
                                            .top(px(6.))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(5.))
                                            .bg(c(p.accent))
                                            .text_size(px(9.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(c(p.cover_bg))
                                            .child("▶ 재생 중"),
                                    )
                                })
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(6.))
                                        .bottom(px(6.))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .bg(c(p.bg).opacity(0.82))
                                        .font(palette_mono_font(&p))
                                        .text_size(px(9.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(p.text))
                                        .child(format_time(track.duration_ms)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(4.))
                                        .top(px(4.))
                                        .child(self.library_track_grip(grip_id, track, cx)),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if active { c(p.accent) } else { title_color })
                                .child(track.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .font(palette_mono_font(&p))
                                .text_size(px(sub_size))
                                .text_color(c(p.muted))
                                .child(format!(
                                    "{} · {}",
                                    folder_label,
                                    format_time(track.duration_ms)
                                )),
                        )
                        .into_any_element(),
                );
            }
        }
        div()
            .id("library-grid-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(8.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .items_start()
                    .children(tiles),
            )
            .into_any_element()
    }

    fn library_thumb_view(
        &self,
        groups: &[(String, String, Vec<Track>)],
        searching: bool,
        current_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Library)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let track_color = parse_css_color(&look.track_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let track_size = look.track_size;
        let card_height = (70.0 * (look.thumbnail_scale / 100.0))
            .clamp(46.0, 112.0)
            .round();
        let drop_bg = c(p.accent).opacity(0.16);
        let mut cards: Vec<AnyElement> = Vec::new();
        let mut row_id = 1000usize;
        for (key, label, tracks) in groups {
            let collapsed = !searching && self.collapsed_library.contains(key);
            let cover = tracks.iter().find_map(|track| track.cover_path.clone());
            let image = self.cover_for_path(cover.as_deref());
            let total_ms: u64 = tracks.iter().map(|track| track.duration_ms).sum();
            let folder_current = Self::folder_is_current(tracks, current_path);
            let key_click = key.clone();
            let key_drop = key.clone();
            let drag_paths: Vec<String> = tracks.iter().map(|track| track.path.clone()).collect();
            let drag_label = format!("{} ({}곡)", label, tracks.len());
            let bg: AnyElement = match image {
                Some(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div().size_full().bg(c(p.cover_bg)).into_any_element(),
            };
            let header = div()
                .id(SharedString::from(format!("lib-thumb-{key}")))
                .relative()
                .w_full()
                .h(px(card_height))
                .flex_none()
                .rounded(px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(if folder_current {
                    c(p.accent)
                } else {
                    c(p.border)
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.toggle_library_folder(&key_click, cx);
                }))
                .on_drag(
                    LibraryDrag {
                        paths: drag_paths,
                        label: drag_label,
                    },
                    move |drag, _position, _window, cx| {
                        cx.new(|_| {
                            DragPreview::new(
                                format!("+ {}", drag.label),
                                c(p.panel_alt),
                                c(p.accent),
                                c(p.text),
                            )
                        })
                    },
                )
                .on_drop::<LibraryFolderDrag>(cx.listener(
                    move |this, drag: &LibraryFolderDrag, window, cx| {
                        this.move_library_folder(&drag.key, &key_drop, window, cx);
                    },
                ))
                .drag_over::<LibraryFolderDrag>(move |style, _drag, _window, _cx| style.bg(drop_bg))
                .child(bg)
                .child(div().absolute().inset_0().bg(c(p.bg).opacity(0.45)))
                .child(
                    v_flex()
                        .absolute()
                        .left(px(12.))
                        .right(px(26.))
                        .bottom(px(8.))
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(title_size))
                                .font_weight(FontWeight::BOLD)
                                .text_color(title_color)
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .font(palette_mono_font(&p))
                                .text_size(px((track_size - 3.0).max(8.0)))
                                .text_color(c(p.muted))
                                .child(format!("{}곡 · {}", tracks.len(), format_time(total_ms))),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(9.))
                        .top(px(7.))
                        .text_size(px(11.))
                        .text_color(c(p.text))
                        .child(if collapsed { "▸" } else { "▾" }),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(28.))
                        .top(px(5.))
                        .child(self.library_folder_grip(key, label, cx)),
                )
                .into_any_element();

            let mut children: Vec<AnyElement> = vec![header];
            if !collapsed {
                for track in tracks {
                    row_id += 1;
                    let path = track.path.clone();
                    let drag_path = track.path.clone();
                    let drag_label = track.title.clone();
                    let menu_track = track.clone();
                    let drop_path = track.path.clone();
                    let drop_folder = track.folder_key.clone();
                    let drop_folder_over = track.folder_key.clone();
                    let grip_id = format!("lib-thumb-track-grip-{row_id}");
                    let active =
                        current_path.is_some_and(|current| current == track.path.to_lowercase());
                    let (custom_bg, dark_ink) = self.track_row_custom(&track.id, active);
                    let has_custom_bg = custom_bg.is_some();
                    let track_color = if dark_ink { c(0x18202a) } else { track_color };
                    let ink_dim = if dark_ink { c(0x3d4755) } else { c(p.dim) };
                    children.push(
                        h_flex()
                            .id(SharedString::from(format!("lib-thumb-track-{row_id}")))
                            .px(px(9.))
                            .py(px(4.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(active, |el| el.bg(c(p.panel_alt)))
                            .when(!active && !has_custom_bg, |el| {
                                el.hover(|style| style.bg(c(p.panel_alt)))
                            })
                            .when_some(custom_bg, |el, bg| el.bg(bg))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.play_library_path(&path, window, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_track_menu(
                                        &menu_track,
                                        TrackMenuSource::Library,
                                        None,
                                        event.position.x.as_f32(),
                                        event.position.y.as_f32(),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .on_drag(
                                LibraryDrag {
                                    paths: vec![drag_path],
                                    label: drag_label,
                                },
                                move |drag, _position, _window, cx| {
                                    cx.new(|_| {
                                        DragPreview::new(
                                            format!("+ {}", drag.label),
                                            c(p.panel_alt),
                                            c(p.accent),
                                            c(p.text),
                                        )
                                    })
                                },
                            )
                            .on_drop::<LibraryTrackReorderDrag>(cx.listener(
                                move |this, drag: &LibraryTrackReorderDrag, window, cx| {
                                    this.move_library_track(
                                        drag,
                                        &drop_path,
                                        &drop_folder,
                                        window,
                                        cx,
                                    );
                                },
                            ))
                            .drag_over::<LibraryTrackReorderDrag>(
                                move |style, drag, _window, _cx| {
                                    if drag.folder_key.eq_ignore_ascii_case(&drop_folder_over) {
                                        style.bg(drop_bg)
                                    } else {
                                        style
                                    }
                                },
                            )
                            .child(
                                div()
                                    .w(px(13.))
                                    .flex_none()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.))
                                    .text_color(ink_dim)
                                    .child(if active { "▶" } else { "♪" }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(track_size))
                                    .text_color(if active { c(p.accent) } else { track_color })
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.5))
                                    .text_color(ink_dim)
                                    .child(format_time(track.duration_ms)),
                            )
                            .child(self.library_track_grip(grip_id, track, cx))
                            .into_any_element(),
                    );
                }
            }
            cards.push(
                v_flex()
                    .w_full()
                    .gap(px(3.))
                    .mb(px(6.))
                    .children(children)
                    .into_any_element(),
            );
        }
        div()
            .id("library-thumb-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(8.))
            .pb(px(8.))
            .children(cards)
            .into_any_element()
    }

    fn nav_item(
        &self,
        target: MarketView,
        icon: IconName,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let p = *self.palette();
        let active = self.view == target;
        let id = SharedString::from(format!("nav-{label}"));
        h_flex()
            .id(id)
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if target == MarketView::Editor {
                    this.open_skin_editor(window, cx);
                }
                this.view = target;
                cx.notify();
            }))
            .child(Icon::new(icon).size(px(15.)).text_color(if active {
                c(p.accent)
            } else {
                c(p.muted)
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { c(p.text) } else { c(p.muted) })
                    .child(label),
            )
            .when(active, |el| {
                el.child(div().flex_1())
                    .child(div().size(px(6.)).rounded_full().bg(c(p.accent)))
            })
    }

    /// Renders the Player view as the persisted `AppCore` layout tree
    /// (library / player / playlist panels, split rows/columns, hidden leaves
    /// skipped). The three panels are composed by `render_layout_node`; the
    /// library sidebar width and the `ui.openLayout` preset menu stay in sync
    /// with `PlayerState.layout`.
    fn render_player(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let viewport_width = window.viewport_size().width.as_f32();
        let player_width = self.player_stage_width(viewport_width);
        let queue_width = self.queue_panel_width(viewport_width);
        self.render_layout_node(&self.state.layout.root, player_width, queue_width, cx)
    }

    fn layout_node_hidden_for_render(&self, node: &LayoutNode) -> bool {
        match node {
            LayoutNode::Panel { panel, hidden } => {
                *hidden
                    || match panel {
                        PanelId::Library => self.library_hidden,
                        PanelId::Playlist => self.playlist_hidden,
                        PanelId::Player => false,
                    }
            }
            LayoutNode::Split { children, .. } => {
                !children.is_empty()
                    && children
                        .iter()
                        .all(|child| self.layout_node_hidden_for_render(child))
            }
        }
    }

    fn render_layout_node(
        &self,
        node: &LayoutNode,
        player_width: f32,
        queue_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            LayoutNode::Panel { panel, .. } => match panel {
                PanelId::Library => {
                    if self.library_hidden {
                        div().into_any_element()
                    } else {
                        self.render_sidebar(cx).into_any_element()
                    }
                }
                PanelId::Player => self.render_player_panel(player_width, cx),
                PanelId::Playlist => {
                    if self.playlist_hidden {
                        div().into_any_element()
                    } else {
                        self.render_playlist_panel(queue_width, cx)
                    }
                }
            },
            LayoutNode::Split {
                direction,
                sizes,
                children,
            } => {
                let visible: Vec<(usize, &LayoutNode)> = children
                    .iter()
                    .enumerate()
                    .filter(|(_, child)| !self.layout_node_hidden_for_render(child))
                    .collect();
                if visible.is_empty() {
                    return div().into_any_element();
                }
                let raw: Vec<LayoutSize> = visible
                    .iter()
                    .map(|(index, _)| sizes.get(*index).copied().unwrap_or(LayoutSize::Fill))
                    .collect();
                let mut effective = raw.clone();
                if visible.len() == 1 {
                    effective[0] = LayoutSize::Fill;
                } else if !raw.iter().any(|size| matches!(size, LayoutSize::Fill)) {
                    if let Some(last) = effective.last_mut() {
                        *last = LayoutSize::Fill;
                    }
                }
                // The player/playlist column is locked: the player keeps its
                // natural height and the playlist takes the remaining space.
                if *direction == LayoutDirection::Column
                    && visible.len() == 2
                    && visible.iter().any(|(_, child)| {
                        matches!(
                            child,
                            LayoutNode::Panel {
                                panel: PanelId::Player,
                                ..
                            }
                        )
                    })
                {
                    for (slot, (_, child)) in visible.iter().enumerate() {
                        effective[slot] = if matches!(
                            child,
                            LayoutNode::Panel {
                                panel: PanelId::Player,
                                ..
                            }
                        ) {
                            LayoutSize::Auto
                        } else {
                            LayoutSize::Fill
                        };
                    }
                }
                let mut container = div().flex().w_full().h_full().min_w(px(0.)).min_h(px(0.));
                container = match direction {
                    LayoutDirection::Row => container.flex_row(),
                    LayoutDirection::Column => container.flex_col().gap(px(12.)),
                };
                for (slot, (_, child)) in visible.iter().enumerate() {
                    let child_el = self.render_layout_node(child, player_width, queue_width, cx);
                    let size = effective[slot];
                    let is_library = matches!(
                        child,
                        LayoutNode::Panel {
                            panel: PanelId::Library,
                            ..
                        }
                    );
                    let slot_el = match direction {
                        LayoutDirection::Row => {
                            let wrap = div().h_full().flex().min_w(px(0.));
                            let wrap = match size {
                                LayoutSize::Fill => wrap.flex_1(),
                                LayoutSize::Auto => wrap.flex_none(),
                                LayoutSize::Px(value) => {
                                    let width = if is_library {
                                        self.sidebar_width()
                                    } else {
                                        value.max(0.0)
                                    };
                                    wrap.w(px(width)).flex_none()
                                }
                            };
                            wrap.child(child_el)
                        }
                        LayoutDirection::Column => {
                            let wrap = div().w_full().min_w(px(0.)).flex().flex_col();
                            let wrap = match size {
                                LayoutSize::Fill => wrap.flex_1().min_h(px(0.)),
                                LayoutSize::Auto => wrap.flex_none(),
                                LayoutSize::Px(value) => wrap.h(px(value.max(0.))).flex_none(),
                            };
                            wrap.child(child_el)
                        }
                    };
                    container = container.child(slot_el.into_any_element());
                }
                container.into_any_element()
            }
        }
    }

    /// Player panel content (skin stage or card + EQ) with the 14 px top/side
    /// padding shared by every preset; the playlist column gap provides the
    /// space below it.
    fn render_player_panel(&self, stage_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let player: AnyElement = if self.skin.is_some() {
            self.render_skin_stage(stage_width, cx)
        } else {
            self.player_card(cx).into_any_element()
        };
        v_flex()
            .w_full()
            .flex_none()
            .gap(px(12.))
            .px(px(14.))
            .pt(px(14.))
            .child(player)
            .when(self.eq_open, |el| el.child(self.eq_panel(cx)))
            .into_any_element()
    }

    /// Renders the active declarative skin (`Modern` template, `Odyssey`, or a
    /// user skin) through `SkinRenderer`-equivalent GPUI painting, resized to
    /// the available player stage width with the skin's anchor layout.
    fn render_skin_stage(&self, stage_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(loaded) = self.skin.as_ref() else {
            return div().into_any_element();
        };
        let [target_width, target_height] = responsive_skin_size(&loaded.bundle.skin, stage_width);
        let mut skin = loaded.bundle.skin.clone();
        skin_core::layout::resize_skin(&mut skin, target_width, target_height);
        let elements = self.skin_elements(&skin.elements, &skin, cx);
        div()
            .relative()
            .w(px(target_width))
            .h(px(target_height))
            .flex_none()
            .overflow_hidden()
            .children(elements)
            .into_any_element()
    }

    fn render_playlist_panel(&self, queue_width: f32, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .h_full()
            .min_h(px(0.))
            .px(px(14.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, _cx| {
                    this.note_external_drag(
                        Some(DropPane::Playlist),
                        event.bounds,
                        event.event.position,
                    );
                },
            ))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.finish_external_drop(paths, Some(DropPane::Playlist), window, cx);
            }))
            .child(self.queue_panel(queue_width, cx))
            .into_any_element()
    }

    fn apply_layout_preset(&mut self, preset: &str, cx: &mut Context<Self>) {
        let layout = layout_for_preset(preset, &self.state.layout);
        let label = layout_preset_label(&layout.preset);
        match self.core.set_layout(layout) {
            Ok(()) => {
                self.state = self.core.state();
                self.library_hidden = self.state.layout.panel_hidden(PanelId::Library);
                self.playlist_hidden = self.state.layout.panel_hidden(PanelId::Playlist);
                self.layout_menu_open = false;
                self.layout_menu_anchor = None;
                self.sidebar_resize = None;
                self.notice = Some(format!("화면 레이아웃: {label}"));
            }
            Err(error) => {
                self.notice = Some(format!("화면 레이아웃 변경 실패: {error}"));
            }
        }
        cx.notify();
    }

    fn reset_layout_preset(&mut self, cx: &mut Context<Self>) {
        let layout = LayoutConfig::default_layout(app_core::DEFAULT_LIBRARY_WIDTH, false, false);
        match self.core.set_layout(layout) {
            Ok(()) => {
                self.state = self.core.state();
                self.library_hidden = false;
                self.playlist_hidden = false;
                self.layout_menu_open = false;
                self.layout_menu_anchor = None;
                self.sidebar_resize = None;
                self.notice = Some("화면 레이아웃 초기화".to_string());
            }
            Err(error) => {
                self.notice = Some(format!("화면 레이아웃 초기화 실패: {error}"));
            }
        }
        cx.notify();
    }

    /// `ui.openLayout` popover: preset rows (same labels/descriptions as the
    /// Tauri `LayoutMenu`) + default reset, anchored below the titlebar on the
    /// right.
    fn render_layout_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let viewport = window.viewport_size();
        let current_preset = self.state.layout.preset.clone();
        let menu_height = 46.0 + LAYOUT_PRESET_INFO.len() as f32 * 48.0 + 46.0 + 12.0;
        // Anchored like the web LayoutMenu: to the left of the clicked button
        // and just below it (clamped to the viewport); keyboard/unknown falls
        // back to the top-right corner under the titlebar.
        let (anchor_x, anchor_y) = self
            .layout_menu_anchor
            .unwrap_or((viewport.width.as_f32() - 16.0, 38.0));
        let (mx, my) = clamp_menu_position(
            anchor_x - 268.0,
            anchor_y + 6.0,
            268.0,
            menu_height,
            viewport.width.as_f32(),
            viewport.height.as_f32(),
        );
        let mut rows: Vec<AnyElement> = Vec::new();
        for (id, label, desc) in LAYOUT_PRESET_INFO {
            let active = current_preset == id;
            let id_owned = id.to_string();
            rows.push(
                div()
                    .id(SharedString::from(format!("layout-preset-{id}")))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if active {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .when(active, |el| el.bg(c(p.accent).opacity(0.14)))
                    .hover(|style| style.bg(c(p.panel_alt)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.apply_layout_preset(&id_owned, cx);
                    }))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active { c(p.accent) } else { c(p.text) })
                                    .child(label),
                            )
                            .child(div().text_size(px(9.5)).text_color(c(p.muted)).child(desc)),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .id("layout-menu")
            .absolute()
            .left(px(mx))
            .top(px(my))
            .w(px(268.))
            .p(px(10.))
            .gap(px(6.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                if this.layout_menu_open {
                    this.layout_menu_open = false;
                    this.layout_menu_anchor = None;
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .pb(px(4.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("화면 레이아웃"),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(layout_preset_label(&current_preset)),
                    ),
            )
            .children(rows)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(c(p.border_soft))
                    .child(
                        Button::new("layout-reset")
                            .compact()
                            .secondary()
                            .label("기본값으로 초기화")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.reset_layout_preset(cx);
                            })),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(8.5))
                            .text_color(c(p.dim))
                            .child("너비는 사이드바 경계 드래그"),
                    ),
            )
            .into_any_element()
    }

    fn player_card(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let track = self.state.current_track.clone();
        let status = self.state.status;
        let (status_label, status_color) = match status {
            PlaybackStatus::Playing => ("재생 중", p.accent),
            PlaybackStatus::Paused => ("일시정지", p.accent_alt),
            PlaybackStatus::Stopped if track.is_some() => ("정지", p.muted),
            PlaybackStatus::Stopped => ("대기", p.dim),
        };
        let title = track
            .as_ref()
            .map(|track| track.title.clone())
            .unwrap_or_else(|| "재생할 곡을 선택하세요".to_string());
        let artist = track
            .as_ref()
            .and_then(|track| track.artist.clone())
            .unwrap_or_else(|| "알 수 없는 아티스트".to_string());
        let album = track
            .as_ref()
            .and_then(|track| track.album.clone())
            .unwrap_or_default();
        let subtitle = if album.is_empty() {
            artist
        } else {
            format!("{artist}  ·  {album}")
        };
        let file = track
            .as_ref()
            .map(|track| track.relative_path.clone())
            .unwrap_or_default();
        let format_badge = track
            .as_ref()
            .map(|track| {
                track
                    .file_name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_uppercase())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let duration = self
            .duration_ms
            .max(track.as_ref().map(|track| track.duration_ms).unwrap_or(0));
        let position = self
            .seek_preview
            .map(|value| value.round() as u64)
            .unwrap_or(self.position_ms)
            .min(duration.max(0));
        let can_seek = track.is_some() && status != PlaybackStatus::Stopped && duration > 0;
        let is_playing = status == PlaybackStatus::Playing;
        let volume_percent = (self.state.volume * 100.0).round() as i32;
        let muted = self.state.volume <= 0.0;

        let cover = match self.cover.clone() {
            Some(image) => div()
                .size_full()
                .child(img(image).size_full().object_fit(ObjectFit::Cover))
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c(p.cover_bg))
                .child(
                    div()
                        .size(px(94.))
                        .rounded_full()
                        .bg(c(p.bg))
                        .border_1()
                        .border_color(c(p.border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(34.))
                                .rounded_full()
                                .bg(c(p.accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Music)
                                        .size(px(15.))
                                        .text_color(c(p.cover_bg)),
                                ),
                        ),
                )
                .into_any_element(),
        };

        let spectrum: AnyElement = if let Some(analog) =
            self.analog_vu_element(false, 0.0, 0.0, SharedString::from("analog-vu-card"), cx)
        {
            analog
        } else if let Some(canvas) = self.visualizer_canvas(DESIGN_WIDTH, DESIGN_HEIGHT) {
            canvas
        } else {
            h_flex()
                .h(px(46.))
                .items_end()
                .gap(px(2.))
                .children(self.spectrum.iter().enumerate().map(|(index, value)| {
                    let height = 5.0 + value.clamp(0.0, 1.0) * 40.0;
                    let bar_color = if index % 7 == 0 {
                        p.accent
                    } else {
                        p.accent_alt
                    };
                    div()
                        .w(px(5.))
                        .h(px(height))
                        .rounded(px(2.))
                        .bg(c(bar_color))
                        .opacity(0.9)
                }))
                .into_any_element()
        };

        v_flex()
            .flex_none()
            .gap(px(14.))
            .p(px(22.))
            .rounded(px(16.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .gap(px(20.))
                    .items_start()
                    .child(
                        div()
                            .size(px(164.))
                            .flex_none()
                            .rounded(px(14.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(c(p.border))
                            .child(cover),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(6.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .items_center()
                                            .px(px(8.))
                                            .py(px(3.))
                                            .rounded(px(999.))
                                            .bg(c(p.panel_alt))
                                            .border_1()
                                            .border_color(c(p.border_soft))
                                            .child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(c(status_color)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(p.text))
                                                    .child(status_label),
                                            ),
                                    )
                                    .when(!format_badge.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(2.))
                                                .rounded(px(5.))
                                                .bg(c(p.accent))
                                                .text_size(px(9.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(c(p.cover_bg))
                                                .child(format_badge),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(29.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(c(p.muted))
                                    .child(subtitle),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(10.5))
                                    .text_color(c(p.dim))
                                    .child(if file.is_empty() {
                                        "momsory gpui prototype".to_string()
                                    } else {
                                        file
                                    }),
                            )
                            .child(div().mt(px(4.)).child(spectrum)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .w(px(46.))
                            .text_right()
                            .font(palette_mono_font(&p))
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(format_time(position)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(Slider::new(&self.seek).disabled(!can_seek)),
                    )
                    .child(
                        div()
                            .w(px(46.))
                            .font(palette_mono_font(&p))
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(format_time(duration)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("btn-prev")
                                    .ghost()
                                    .icon(IconName::SkipBack)
                                    .tooltip("이전 곡")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.step_track(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-play")
                                    .primary()
                                    .icon(if is_playing {
                                        IconName::Pause
                                    } else {
                                        IconName::Play
                                    })
                                    .label(if is_playing { "일시정지" } else { "재생" })
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_play(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-next")
                                    .ghost()
                                    .icon(IconName::SkipForward)
                                    .tooltip("다음 곡")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.step_track(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-stop")
                                    .ghost()
                                    .icon(IconName::Square)
                                    .tooltip("정지")
                                    .disabled(status == PlaybackStatus::Stopped)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.stop(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("btn-mute")
                                    .ghost()
                                    .icon(if muted {
                                        IconName::VolumeX
                                    } else {
                                        IconName::Volume2
                                    })
                                    .tooltip(if muted {
                                        "음소거 해제"
                                    } else {
                                        "음소거"
                                    })
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_mute(window, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .w(px(132.))
                                    .child(Slider::new(&self.volume).accessibility_label("볼륨")),
                            )
                            .child(
                                div()
                                    .w(px(34.))
                                    .text_right()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(11.))
                                    .text_color(c(p.muted))
                                    .child(format!("{volume_percent}")),
                            ),
                    ),
            )
    }

    fn queue_groups(&self) -> Vec<(String, String, Vec<(usize, Track)>)> {
        group_queue_tracks(&self.state.queue, |_| true)
    }

    /// Folder groups of the queue in queue order, keeping only entries whose
    /// queue index passes `include`. Search mode passes the match set, so the
    /// result looks like the normal grouped views with every group restricted
    /// to its matching tracks (groups without matches are omitted).
    fn queue_groups_filtered(
        &self,
        include: impl Fn(usize) -> bool,
    ) -> Vec<(String, String, Vec<(usize, Track)>)> {
        group_queue_tracks(&self.state.queue, include)
    }

    fn playlist_view_button(
        &self,
        target: PlaylistView,
        icon: IconName,
        label: &'static str,
        current: PlaylistView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let active = target == current;
        div()
            .id(SharedString::from(format!("pl-view-{label}")))
            .size(px(23.))
            .flex_none()
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.set_playlist_view(target, cx);
            }))
            .child(Icon::new(icon).size(px(14.)).text_color(if active {
                c(p.accent)
            } else {
                c(p.muted)
            }))
            .into_any_element()
    }

    fn set_playlist_view(&mut self, view: PlaylistView, cx: &mut Context<Self>) {
        if self.state.playlist_view == view {
            return;
        }
        match self.core.set_playlist_view(view) {
            Ok(()) => self.state = self.core.state(),
            Err(error) => self.notice = Some(error),
        }
        self.queue_menu_open = false;
        self.queue_sort_open = false;
        self.smart_menu_open = false;
        cx.notify();
    }

    /// Toggles the playlist colored-only filter (Tauri Playlist's
    /// `onlyColored`); it is a view filter only and is not persisted.
    fn toggle_queue_colored_filter(&mut self, cx: &mut Context<Self>) {
        self.queue_only_colored = !self.queue_only_colored;
        self.queue_menu_open = false;
        self.queue_sort_open = false;
        self.smart_menu_open = false;
        cx.notify();
    }

    /// Reorders a track within its folder group. The playlist is painted
    /// grouped by folder, so when a folder's tracks are not contiguous in the
    /// flat queue (e.g. tracks appended later by a library drop or M3U import)
    /// the folder's slots are swapped in place with `move_track` pairs, which
    /// keeps the folder's position in the list stable.
    fn move_queue_track(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to || from >= self.state.queue.len() || to >= self.state.queue.len() {
            return;
        }
        let folder_keys: Vec<String> = self
            .state
            .queue
            .iter()
            .map(|track| track.folder_key.clone())
            .collect();
        let keys: Vec<&str> = folder_keys.iter().map(String::as_str).collect();
        let result = match group_reorder_swaps(&keys, from, to) {
            None => self.core.move_track(from, to),
            Some(swaps) => {
                let mut result = Ok(());
                for (p, q) in swaps {
                    result = self.swap_queue_positions(p, q);
                    if result.is_err() {
                        break;
                    }
                }
                result
            }
        };
        match result {
            Ok(()) => self.after_core_change(window, cx),
            Err(error) => {
                self.notice = Some(format!("순서 변경 실패: {error}"));
                cx.notify();
            }
        }
    }

    /// Swaps the tracks at two flat queue positions (two `move_track` calls for
    /// non-adjacent positions; other tracks keep their positions).
    fn swap_queue_positions(&mut self, p: usize, q: usize) -> Result<(), String> {
        let (p, q) = if p <= q { (p, q) } else { (q, p) };
        if p == q {
            return Ok(());
        }
        self.core.move_track(p, q)?;
        if q - 1 != p {
            self.core.move_track(q - 1, p)?;
        }
        Ok(())
    }

    fn move_queue_folder(
        &mut self,
        folder_key: &str,
        target_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if folder_key == target_key {
            return;
        }
        let order: Vec<String> = self
            .queue_groups()
            .into_iter()
            .map(|(key, _, _)| key)
            .collect();
        let Some(from) = order.iter().position(|key| key == folder_key) else {
            return;
        };
        let Some(to) = order.iter().position(|key| key == target_key) else {
            return;
        };
        let after = from < to;
        match self.core.move_folder(folder_key, target_key, after) {
            Ok(()) => self.after_core_change(window, cx),
            Err(error) => {
                self.notice = Some(format!("폴더 순서 변경 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn remove_queue_folder(
        &mut self,
        folder_key: &str,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self
            .state
            .queue
            .iter()
            .filter(|track| track.folder_key == folder_key)
            .count();
        if count == 0 {
            return;
        }
        match self.core.remove_folder(folder_key) {
            Ok(()) => {
                self.collapsed_queue.remove(folder_key);
                self.notice = Some(format!("재생목록에서 폴더 삭제: {label} ({count}곡)"));
                self.after_core_change(window, cx);
            }
            Err(error) => {
                self.notice = Some(format!("폴더 삭제 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn remove_queue_track(
        &mut self,
        index: usize,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.state.queue.len() {
            return;
        }
        match self.core.remove_track(index) {
            Ok(()) => {
                self.notice = Some(format!("재생목록에서 삭제: {title}"));
                self.after_core_change(window, cx);
            }
            Err(error) => {
                self.notice = Some(format!("곡 삭제 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn open_track_menu(
        &mut self,
        track: &Track,
        source: TrackMenuSource,
        queue_index: Option<usize>,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .state
            .track_colors
            .get(&track.id)
            .cloned()
            .unwrap_or_default();
        self.track_menu = Some(TrackMenuState {
            track_id: track.id.clone(),
            title: track.title.clone(),
            path: track.path.clone(),
            source,
            queue_index,
            x,
            y,
            error: None,
        });
        self.track_color_input
            .update(cx, |input, cx| input.set_value(current, window, cx));
        cx.notify();
    }

    fn close_track_menu(&mut self, cx: &mut Context<Self>) {
        if self.track_menu.take().is_some() {
            cx.notify();
        }
    }

    fn apply_track_menu_color(&mut self, color: Option<&str>, cx: &mut Context<Self>) {
        let Some(menu) = self.track_menu.clone() else {
            return;
        };
        match self.core.set_track_color(&menu.track_id, color) {
            Ok(()) => {
                self.state = self.core.state();
                self.track_menu = None;
                self.notice = Some(match color {
                    Some(hex) => format!("곡 배경색 적용: {} ({hex})", menu.title),
                    None => format!("곡 배경색을 기본으로 복원: {}", menu.title),
                });
                cx.notify();
            }
            Err(error) => {
                if let Some(open) = self.track_menu.as_mut() {
                    open.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    fn apply_track_menu_custom_color(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = self.track_menu.clone() else {
            return;
        };
        let value = self.track_color_input.read(cx).value().trim().to_string();
        if value.is_empty() {
            if let Some(open) = self.track_menu.as_mut() {
                open.error = Some("#rrggbb 형식의 색상을 입력하세요".to_string());
            }
            cx.notify();
            return;
        }
        let normalized = if value.starts_with('#') {
            value
        } else {
            format!("#{value}")
        };
        match self.core.set_track_color(&menu.track_id, Some(&normalized)) {
            Ok(()) => {
                self.state = self.core.state();
                self.track_menu = None;
                self.notice = Some(format!("곡 배경색 적용: {} ({normalized})", menu.title));
                cx.notify();
            }
            Err(error) => {
                if let Some(open) = self.track_menu.as_mut() {
                    open.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    fn reveal_track_in_explorer(&mut self, path: &str, cx: &mut Context<Self>) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt as _;
            let mut command = std::process::Command::new("explorer");
            command.raw_arg(explorer_select_arg(path));
            match command.spawn() {
                Ok(_) => self.notice = Some(format!("탐색기에서 열기: {path}")),
                Err(error) => {
                    self.notice = Some(format!("탐색기를 열 수 없습니다: {error}"));
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.notice = Some(format!(
                "이 플랫폼에서는 탐색기 열기를 지원하지 않습니다: {path}"
            ));
        }
        self.track_menu = None;
        cx.notify();
    }

    /// `album-cover-finder` action plugin: builds the query from the core,
    /// downloads artwork off the UI thread (`cover_finder::fetch_cover`), then
    /// applies it on the UI thread (writes `cover.jpg` or a dated cover into
    /// the track folder, refreshes covers/state and shows a notice).
    fn find_cover_for_track(&mut self, track_id: &str, cx: &mut Context<Self>) {
        self.track_menu = None;
        let query = match self.core.cover_query_for_track(track_id) {
            Ok(query) => query,
            Err(error) => {
                self.notice = Some(format!("커버 찾기 실패: {error}"));
                cx.notify();
                return;
            }
        };
        self.notice = Some(format!("앨범 커버 검색 중: {}…", query.title));
        let fetch_query = query.clone();
        let task = cx
            .background_executor()
            .spawn(async move { app_core::cover_finder::fetch_cover(&fetch_query) });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| app.finish_cover_finder(&query, outcome, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_cover_finder(
        &mut self,
        query: &app_core::CoverQuery,
        outcome: Result<app_core::DownloadedCover, String>,
        cx: &mut Context<Self>,
    ) {
        let result =
            outcome.and_then(|downloaded| self.core.apply_downloaded_cover(query, downloaded));
        match result {
            Ok(result) => {
                self.state = self.core.state();
                self.ensure_library_covers();
                self.notice = Some(format!(
                    "앨범 커버 찾음: {} · {} ({}) — {}곡 커버 갱신",
                    result.matched_artist,
                    result.matched_album,
                    result.provider,
                    result.updated_tracks
                ));
            }
            Err(error) => {
                self.notice = Some(format!("커버 찾기 실패: {error}"));
            }
        }
        cx.notify();
    }

    fn track_menu_action(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        destructive: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = *self.palette();
        let label = label.into();
        h_flex()
            .id(SharedString::from(id.to_string()))
            .w_full()
            .items_center()
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.border_soft))
            .cursor_pointer()
            .hover(|style| style.border_color(c(p.accent)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| action(this, window, cx)))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if destructive {
                        c(p.accent_alt)
                    } else {
                        c(p.text)
                    })
                    .child(label),
            )
            .into_any_element()
    }

    fn track_row_custom(&self, track_id: &str, active: bool) -> (Option<Hsla>, bool) {
        if active {
            return (None, false);
        }
        match self.state.track_colors.get(track_id) {
            Some(hex) => (
                parse_css_color(hex),
                custom_track_color_luminance(hex).is_some_and(|lum| lum > 0.42),
            ),
            None => (None, false),
        }
    }

    /// Right-click AIMP VU skin picker: lists `list_skins` (built-in
    /// meter1/meter2 plus `.zip` / folder skins from `plugins/vumeter`),
    /// checks the active skin, and switches on click.
    fn render_vu_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let (Some(menu), Some(runtime)) = (self.vu_menu.as_ref(), self.vu_analog.as_ref()) else {
            return div().into_any_element();
        };
        let viewport = window.viewport_size();
        let row_height = 25.0;
        let menu_height = 40.0 + runtime.skins.len() as f32 * (row_height + 2.0) + 34.0 + 10.0;
        let (mx, my) = clamp_menu_position(
            menu.x,
            menu.y,
            218.0,
            menu_height,
            viewport.width.as_f32(),
            viewport.height.as_f32(),
        );
        let items: Vec<AnyElement> = runtime
            .skins
            .iter()
            .map(|skin| {
                let active = skin.id == runtime.active_skin;
                let skin_id = skin.id.clone();
                div()
                    .id(SharedString::from(format!("vu-skin-{}", skin.id)))
                    .h(px(row_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |el| el.bg(c(p.accent).opacity(0.14)))
                    .hover(|style| style.bg(c(p.panel_alt)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.select_vu_skin(&skin_id, cx);
                    }))
                    .child(
                        div()
                            .w(px(11.))
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(c(p.accent))
                            .child(if active { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(c(p.text))
                            .child(skin.name.clone()),
                    )
                    .when(skin.built_in, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(4.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(c(p.accent).opacity(0.3))
                                .bg(c(p.accent).opacity(0.08))
                                .font(palette_mono_font(&p))
                                .text_size(px(8.5))
                                .text_color(c(p.accent_alt))
                                .child("내장"),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("vu-skin-menu")
            .absolute()
            .left(px(mx))
            .top(px(my))
            .w(px(218.))
            .p(px(5.))
            .gap(px(2.))
            .rounded(px(10.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                if this.vu_menu.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(c(p.border_soft))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("VU 미터 스킨"),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child("plugins\\vumeter"),
                    ),
            )
            .children(items)
            .child(
                div()
                    .mt(px(4.))
                    .pt(px(5.))
                    .px(px(8.))
                    .pb(px(3.))
                    .border_t_1()
                    .border_color(c(p.border_soft))
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child(".zip 추가 후 우클릭하면 목록이 갱신됩니다"),
            )
            .into_any_element()
    }

    fn render_track_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let Some(menu) = self.track_menu.clone() else {
            return div().into_any_element();
        };
        let current = self.state.track_colors.get(&menu.track_id).cloned();
        let viewport = window.viewport_size();
        let cover_label = cover_finder_menu_label(&self.state.plugins);
        let mut menu_height = if menu.source == TrackMenuSource::Queue {
            292.0
        } else {
            258.0
        };
        if cover_label.is_some() {
            menu_height += 38.0;
        }
        let (mx, my) = clamp_menu_position(
            menu.x,
            menu.y,
            284.0,
            menu_height,
            viewport.width.as_f32(),
            viewport.height.as_f32(),
        );
        let source_label = match menu.source {
            TrackMenuSource::Library => "라이브러리",
            TrackMenuSource::Queue => "재생목록",
        };
        let mut swatches: Vec<AnyElement> = Vec::new();
        swatches.push(
            div()
                .id("track-menu-swatch-none")
                .size(px(24.))
                .flex_none()
                .rounded(px(6.))
                .bg(c(p.cover_bg))
                .border_2()
                .border_color(if current.is_none() {
                    c(p.text)
                } else {
                    c(p.border)
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.border_color(c(p.accent)))
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.apply_track_menu_color(None, cx);
                }))
                .child(div().text_size(px(12.)).text_color(c(p.muted)).child("∅"))
                .into_any_element(),
        );
        for (_, value) in TRACK_COLOR_PRESETS {
            let swatch = parse_css_color(value).unwrap_or(c(p.panel_alt));
            let selected = current.as_deref() == Some(*value);
            let hex = value.to_string();
            swatches.push(
                div()
                    .id(SharedString::from(format!(
                        "track-menu-swatch-{}",
                        value.trim_start_matches('#')
                    )))
                    .size(px(24.))
                    .flex_none()
                    .rounded(px(6.))
                    .bg(swatch)
                    .border_2()
                    .border_color(if selected { c(p.text) } else { c(p.border) })
                    .cursor_pointer()
                    .hover(|style| style.border_color(c(p.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.apply_track_menu_color(Some(&hex), cx);
                    }))
                    .into_any_element(),
            );
        }
        let source = menu.source;
        let play_path = menu.path.clone();
        let play_index = menu.queue_index;
        let reveal_path = menu.path.clone();
        let delete_title = menu.title.clone();
        let delete_index = menu.queue_index;
        let cover_track_id = menu.track_id.clone();
        v_flex()
            .id("track-menu")
            .absolute()
            .left(px(mx))
            .top(px(my))
            .w(px(284.))
            .p(px(10.))
            .gap(px(8.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                this.close_track_menu(cx);
            }))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child(menu.title.clone()),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(match &current {
                                Some(hex) => format!("배경색 {hex} · {source_label}"),
                                None => format!("기본 배경 · {source_label}"),
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("배경색"),
                    )
                    .child(h_flex().gap(px(4.)).items_center().children(swatches)),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .rounded(px(7.))
                            .bg(c(p.panel_alt))
                            .child(Input::new(&self.track_color_input).cleanable(true)),
                    )
                    .child(self.editor_action_button(
                        "track-menu-color-apply".to_string(),
                        "적용",
                        false,
                        cx,
                        |this, cx| this.apply_track_menu_custom_color(cx),
                    )),
            )
            .when_some(menu.error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(px(10.))
                        .text_color(c(p.accent_alt))
                        .child(error),
                )
            })
            .child(div().w_full().h(px(1.)).bg(c(p.border_soft)))
            .child(self.track_menu_action(
                "track-menu-play",
                "▶ 재생",
                false,
                cx,
                move |this, window, cx| {
                    this.track_menu = None;
                    match source {
                        TrackMenuSource::Library => this.play_library_path(&play_path, window, cx),
                        TrackMenuSource::Queue => {
                            if let Some(index) = play_index {
                                this.play_queue_index(index, window, cx);
                            }
                        }
                    }
                    cx.notify();
                },
            ))
            .child(self.track_menu_action(
                "track-menu-reveal",
                "폴더에서 보기",
                false,
                cx,
                move |this, _window, cx| this.reveal_track_in_explorer(&reveal_path, cx),
            ))
            .when_some(cover_label, |el, label| {
                el.child(self.track_menu_action(
                    "track-menu-cover-finder",
                    label,
                    false,
                    cx,
                    move |this, _window, cx| this.find_cover_for_track(&cover_track_id, cx),
                ))
            })
            .when(delete_index.is_some(), |el| {
                el.child(self.track_menu_action(
                    "track-menu-delete",
                    "재생목록에서 삭제",
                    true,
                    cx,
                    move |this, window, cx| {
                        if let Some(index) = delete_index {
                            this.request_remove_queue_track(index, &delete_title, window, cx);
                        }
                    },
                ))
            })
            .into_any_element()
    }

    fn request_remove_queue_track(
        &mut self,
        index: usize,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.track_menu = None;
        if self.state.confirm_delete {
            self.pending_delete = Some(PendingDelete::QueueTrack {
                index,
                title: title.to_string(),
            });
            cx.notify();
        } else {
            self.remove_queue_track(index, title, window, cx);
        }
    }

    fn request_remove_queue_folder(
        &mut self,
        folder_key: &str,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.track_menu = None;
        if self.state.confirm_delete {
            self.pending_delete = Some(PendingDelete::QueueFolder {
                key: folder_key.to_string(),
                label: label.to_string(),
            });
            cx.notify();
        } else {
            self.remove_queue_folder(folder_key, label, window, cx);
        }
    }

    fn confirm_pending_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        match pending {
            PendingDelete::QueueTrack { index, title } => {
                self.remove_queue_track(index, &title, window, cx)
            }
            PendingDelete::QueueFolder { key, label } => {
                self.remove_queue_folder(&key, &label, window, cx)
            }
        }
        cx.notify();
    }

    fn cancel_pending_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        cx.notify();
    }

    fn render_confirm_delete(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let (heading, message) = match &self.pending_delete {
            Some(PendingDelete::QueueTrack { title, .. }) => (
                "재생목록에서 삭제",
                format!("\"{title}\" 곡을 재생목록에서 삭제할까요? 원본 파일은 그대로 유지됩니다."),
            ),
            Some(PendingDelete::QueueFolder { label, .. }) => (
                "재생목록에서 폴더 삭제",
                format!(
                    "\"{label}\" 폴더의 모든 곡을 재생목록에서 삭제할까요? 원본 파일은 그대로 유지됩니다."
                ),
            ),
            None => return div().into_any_element(),
        };
        div()
            .id("confirm-delete-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(c(p.bg).opacity(0.72))
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(390.))
                    .rounded(px(14.))
                    .bg(c(p.panel))
                    .border_1()
                    .border_color(c(p.border))
                    .p(px(16.))
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child(heading),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(message),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(self.editor_action_button(
                                "confirm-delete-cancel".to_string(),
                                "취소",
                                false,
                                cx,
                                |this, cx| this.cancel_pending_delete(cx),
                            ))
                            .child(self.editor_action_button_window(
                                "confirm-delete-ok".to_string(),
                                "삭제",
                                true,
                                cx,
                                |this, window, cx| this.confirm_pending_delete(window, cx),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn add_library_drag_to_playlist(
        &mut self,
        drag: &LibraryDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drag.paths.is_empty() {
            return;
        }
        match self.core.add_library_paths_to_playlist(&drag.paths) {
            Ok(added) if added > 0 => {
                self.after_core_change(window, cx);
                self.notice = Some(format!("재생목록에 {added}곡 추가: {}", drag.label));
                cx.notify();
            }
            Ok(_) => {
                self.notice = Some(format!("이미 재생목록에 있습니다: {}", drag.label));
                cx.notify();
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    fn toggle_queue_sort_menu(&mut self, cx: &mut Context<Self>) {
        self.queue_sort_open = !self.queue_sort_open;
        if self.queue_sort_open {
            self.queue_menu_open = false;
            self.smart_menu_open = false;
        }
        cx.notify();
    }

    fn toggle_smart_menu(&mut self, cx: &mut Context<Self>) {
        self.smart_menu_open = !self.smart_menu_open;
        if self.smart_menu_open {
            self.queue_menu_open = false;
            self.queue_sort_open = false;
            self.state = self.core.state();
        } else {
            self.smart_rename_target = None;
        }
        cx.notify();
    }

    fn sort_queue(&mut self, key: SortKey, window: &mut Window, cx: &mut Context<Self>) {
        match self.core.sort_queue(key, self.queue_sort_descending) {
            Ok(()) => {
                self.queue_sort_key = Some(key);
                self.queue_sort_open = false;
                self.after_core_change(window, cx);
            }
            Err(error) => {
                self.notice = Some(format!("정렬 실패: {error}"));
                cx.notify();
            }
        }
    }

    fn toggle_sort_direction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.queue_sort_descending = !self.queue_sort_descending;
        if let Some(key) = self.queue_sort_key {
            match self.core.sort_queue(key, self.queue_sort_descending) {
                Ok(()) => self.after_core_change(window, cx),
                Err(error) => self.notice = Some(error),
            }
        }
        cx.notify();
    }

    fn apply_smart_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let query = query.to_string();
        self.queue_search.update(cx, |input, cx| {
            input.set_value(query.clone(), window, cx);
        });
        self.queue_query = query;
        self.smart_menu_open = false;
        self.smart_rename_target = None;
        cx.notify();
    }

    fn begin_rename_smart_playlist(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.smart_rename_target = Some(name.to_string());
        self.smart_menu_open = true;
        self.smart_name_input.update(cx, |input, cx| {
            input.set_value(name.to_string(), window, cx)
        });
        cx.notify();
    }

    fn cancel_smart_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.smart_rename_target = None;
        self.smart_name_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn save_smart_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.smart_name_input.read(cx).value().trim().to_string();
        if let Some(old_name) = self.smart_rename_target.clone() {
            match self.core.rename_smart_playlist(&old_name, &name) {
                Ok(_) => {
                    self.state = self.core.state();
                    self.smart_rename_target = None;
                    self.smart_name_input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    self.notice = Some(format!("스마트 재생목록 이름 변경: {old_name} → {name}"));
                }
                Err(error) => self.notice = Some(error),
            }
            cx.notify();
            return;
        }
        let query = self.queue_query.trim().to_string();
        match self.core.save_smart_playlist(&name, &query) {
            Ok(_) => {
                self.state = self.core.state();
                self.smart_name_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.notice = Some(format!("스마트 재생목록 저장: {name}"));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn delete_smart_playlist(&mut self, name: &str, cx: &mut Context<Self>) {
        match self.core.delete_smart_playlist(name) {
            Ok(()) => {
                self.state = self.core.state();
                if self
                    .smart_rename_target
                    .as_deref()
                    .is_some_and(|target| target.eq_ignore_ascii_case(name))
                {
                    self.smart_rename_target = None;
                }
                self.notice = Some(format!("스마트 재생목록 삭제: {name}"));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn queue_icon_button(
        &self,
        id: &'static str,
        icon: IconName,
        active: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut MomsoryApp, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = *self.palette();
        div()
            .id(SharedString::from(id))
            .size(px(23.))
            .flex_none()
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                action(this, window, cx);
            }))
            .child(Icon::new(icon).size(px(14.)).text_color(if active {
                c(p.accent)
            } else {
                c(p.muted)
            }))
            .into_any_element()
    }

    fn render_queue_sort_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let entries: [(&'static str, &'static str, SortKey); 6] = [
            ("title", "제목순", SortKey::Title),
            ("artist", "아티스트순", SortKey::Artist),
            ("album", "앨범순", SortKey::Album),
            ("duration", "시간순", SortKey::Duration),
            ("file-name", "파일명순", SortKey::FileName),
            ("folder", "폴더순", SortKey::Folder),
        ];
        let mut rows: Vec<AnyElement> = Vec::new();
        for (id, label, key) in entries {
            let active = self.queue_sort_key == Some(key);
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("sort-{id}")))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(active, |el| el.bg(c(p.panel)))
                    .when(!active, |el| el.hover(|style| style.bg(c(p.panel))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.sort_queue(key, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active { c(p.accent) } else { c(p.text) })
                            .child(label),
                    )
                    .when(active, |el| {
                        el.child(
                            Icon::new(IconName::Check)
                                .size(px(12.))
                                .text_color(c(p.accent)),
                        )
                    })
                    .into_any_element(),
            );
        }
        v_flex()
            .absolute()
            .top(px(42.))
            .right(px(8.))
            .w(px(220.))
            .p(px(10.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.accent))
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::ArrowUpDown)
                            .size(px(13.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("재생목록 정렬"),
                    )
                    .child(
                        div()
                            .id("sort-menu-close")
                            .size(px(20.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.panel)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.queue_sort_open = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X).size(px(12.)).text_color(c(p.muted))),
                    ),
            )
            .child(self.editor_action_button_window(
                "sort-direction".to_string(),
                format!(
                    "방향: {}",
                    if self.queue_sort_descending {
                        "내림차순 ↓"
                    } else {
                        "오름차순 ↑"
                    }
                ),
                false,
                cx,
                |this, window, cx| this.toggle_sort_direction(window, cx),
            ))
            .children(rows)
            .into_any_element()
    }

    fn render_smart_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let items = self.state.smart_playlists.clone();
        let active_query = self.queue_query.trim().to_string();
        let mut rows: Vec<AnyElement> = Vec::new();
        if items.is_empty() {
            rows.push(
                div()
                    .px(px(2.))
                    .py(px(4.))
                    .text_size(px(10.5))
                    .text_color(c(p.dim))
                    .child("저장된 스마트 재생목록이 없습니다.")
                    .into_any_element(),
            );
        }
        let rename_target = self.smart_rename_target.clone();
        for (index, item) in items.iter().enumerate() {
            let query_apply = item.query.clone();
            let name_delete = item.name.clone();
            let name_rename = item.name.clone();
            let renaming = rename_target
                .as_deref()
                .is_some_and(|target| target.eq_ignore_ascii_case(&item.name));
            let active =
                renaming || (!active_query.is_empty() && item.query.trim() == active_query);
            rows.push(
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(7.))
                    .when(active, |el| el.bg(c(p.panel)))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("smart-apply-{index}")))
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(6.))
                            .items_center()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .when(!active, |el| el.hover(|style| style.bg(c(p.panel))))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.apply_smart_query(&query_apply, window, cx);
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if active {
                                                c(p.accent)
                                            } else {
                                                c(p.text)
                                            })
                                            .child(item.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font(palette_mono_font(&p))
                                            .text_size(px(9.))
                                            .text_color(c(p.dim))
                                            .child(item.query.clone()),
                                    ),
                            )
                            .when(active, |el| {
                                el.child(div().size(px(6.)).rounded_full().bg(c(p.accent)))
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("smart-rename-{index}")))
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.cover_bg)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.begin_rename_smart_playlist(&name_rename, window, cx);
                            }))
                            .child(
                                Icon::new(IconName::FilePenLine)
                                    .size(px(11.))
                                    .text_color(c(p.muted)),
                            ),
                    )
                    .when(
                        !active_query.is_empty() && item.query.trim() != active_query.as_str(),
                        |el| {
                            let name_overwrite = item.name.clone();
                            el.child(
                                div()
                                    .id(SharedString::from(format!("smart-overwrite-{index}")))
                                    .size(px(22.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(c(p.cover_bg)))
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.overwrite_smart_playlist(&name_overwrite, cx);
                                        },
                                    ))
                                    .child(
                                        Icon::new(IconName::RotateCw)
                                            .size(px(11.))
                                            .text_color(c(p.accent)),
                                    ),
                            )
                        },
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("smart-delete-{index}")))
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.cover_bg)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.delete_smart_playlist(&name_delete, cx);
                            }))
                            .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.muted))),
                    )
                    .into_any_element(),
            );
        }
        let save_area: AnyElement = if let Some(old_name) = self.smart_rename_target.clone() {
            v_flex()
                .gap(px(4.))
                .child(
                    div()
                        .px(px(2.))
                        .text_size(px(10.))
                        .text_color(c(p.muted))
                        .child(format!("이름 변경 중: {old_name}")),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .rounded(px(8.))
                                .bg(c(p.panel))
                                .child(Input::new(&self.smart_name_input).cleanable(true)),
                        )
                        .child(self.editor_action_button_window(
                            "smart-rename-save".to_string(),
                            "이름 저장",
                            true,
                            cx,
                            |this, window, cx| this.save_smart_playlist(window, cx),
                        ))
                        .child(self.editor_action_button_window(
                            "smart-rename-cancel".to_string(),
                            "취소",
                            false,
                            cx,
                            |this, window, cx| this.cancel_smart_rename(window, cx),
                        )),
                )
                .into_any_element()
        } else if active_query.is_empty() {
            div()
                .px(px(2.))
                .text_size(px(10.))
                .text_color(c(p.dim))
                .child("검색식을 입력하면 현재 검색을 스마트 재생목록으로 저장할 수 있습니다.")
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .rounded(px(8.))
                        .bg(c(p.panel))
                        .child(Input::new(&self.smart_name_input).cleanable(true)),
                )
                .child(self.editor_action_button_window(
                    "smart-save".to_string(),
                    "저장",
                    true,
                    cx,
                    |this, window, cx| this.save_smart_playlist(window, cx),
                ))
                .into_any_element()
        };
        v_flex()
            .absolute()
            .top(px(42.))
            .right(px(8.))
            .w(px(330.))
            .p(px(10.))
            .gap(px(8.))
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.accent))
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::Bookmark)
                            .size(px(13.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("스마트 재생목록"),
                    )
                    .child(
                        div()
                            .id("smart-menu-close")
                            .size(px(20.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.panel)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.smart_menu_open = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X).size(px(12.)).text_color(c(p.muted))),
                    ),
            )
            .child(
                v_flex()
                    .id("smart-list-scroll")
                    .gap(px(1.))
                    .when(items.len() > 5, |el| el.max_h(px(170.)).overflow_y_scroll())
                    .children(rows),
            )
            .child(div().h(px(1.)).w_full().bg(c(p.border_soft)))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("현재 검색 저장"),
                    )
                    .child(save_area),
            )
            .into_any_element()
    }

    fn toggle_queue_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.queue_menu_open = !self.queue_menu_open;
        if self.queue_menu_open {
            self.queue_sort_open = false;
            self.smart_menu_open = false;
            let _ = self.core.sync_m3u_paths();
            self.state = self.core.state();
            if self.m3u_input.read(cx).value().trim().is_empty() {
                let default = self
                    .state_path
                    .parent()
                    .map(|dir| dir.join("playlists").join("momsory.m3u"))
                    .unwrap_or_else(|| PathBuf::from("momsory.m3u"))
                    .to_string_lossy()
                    .to_string();
                self.m3u_input
                    .update(cx, |input, cx| input.set_value(default, window, cx));
            }
        }
        cx.notify();
    }

    fn export_queue_m3u(&mut self, cx: &mut Context<Self>) {
        let path = self.m3u_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.notice = Some("M3U 파일 경로를 입력하세요".to_string());
            cx.notify();
            return;
        }
        match self.core.export_m3u(&path) {
            Ok(count) => {
                let _ = self.core.sync_m3u_paths();
                self.state = self.core.state();
                self.queue_menu_open = false;
                self.notice = Some(format!("M3U 저장 완료: {count}곡 → {path}"));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn import_queue_m3u(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.m3u_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.notice = Some("M3U 파일 경로를 입력하세요".to_string());
            cx.notify();
            return;
        }
        self.import_m3u_path(&path, window, cx);
    }

    fn import_m3u_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.core.import_m3u(path) {
            Ok(tracks) => {
                let count = tracks.len();
                let _ = self.core.sync_m3u_paths();
                self.queue_menu_open = false;
                self.after_core_change(window, cx);
                self.notice = Some(if count > 0 {
                    format!("M3U 열기 완료: {count}곡 추가됨")
                } else {
                    "M3U 열기 완료: 새로 추가된 곡이 없습니다 (이미 재생목록에 있음)".to_string()
                });
                cx.notify();
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    fn queue_panel(&self, panel_width: f32, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let query = self.queue_query.trim().to_string();
        let searching = !query.is_empty();
        let only_colored = self.queue_only_colored;
        let filtering = searching || only_colored;
        let queue_len = self.state.queue.len();
        let view = self.state.playlist_view;
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let scale = (look.thumbnail_scale / 100.0).clamp(0.6, 1.6);
        let matches: Vec<usize> = if searching {
            self.core.search_queue(&query)
        } else {
            Vec::new()
        };
        // Tauri parity: the advanced-search matches and the colored-only
        // filter are combined (AND) into the queue indices shown by every
        // playlist view.
        let visible = queue_visible_indices(
            queue_len,
            searching.then_some(matches.as_slice()),
            only_colored,
            |index| {
                self.state
                    .queue
                    .get(index)
                    .is_some_and(|track| self.state.track_colors.contains_key(&track.id))
            },
        );
        let groups = if filtering {
            self.queue_groups_filtered(|index| visible.binary_search(&index).is_ok())
        } else {
            self.queue_groups()
        };
        let folder_count = groups.len();
        let available = (panel_width - 26.0).max(240.0);
        let gallery_min = 168.0 * scale;
        let gallery_cols = (((available + 12.0) / (gallery_min + 12.0)).floor() as usize).max(1);
        let gallery_tile =
            ((available - 12.0 * (gallery_cols as f32 - 1.0)) / gallery_cols as f32).max(96.0);
        let masonry_min = 236.0 * scale;
        let masonry_cols = (((available + 12.0) / (masonry_min + 12.0)).floor() as usize).max(1);
        let masonry_col =
            ((available - 12.0 * (masonry_cols as f32 - 1.0)) / masonry_cols as f32).max(140.0);
        let counts = match (searching, only_colored) {
            (true, true) => format!("{} / {}곡 · 검색 · 색 지정", visible.len(), queue_len),
            (true, false) => format!("{} / {}곡 · 검색", visible.len(), queue_len),
            (false, true) => format!("{} / {}곡 · 색 지정", visible.len(), queue_len),
            (false, false) => match view {
                PlaylistView::List => format!("{queue_len}곡 · {folder_count}폴더"),
                PlaylistView::Gallery => format!("{folder_count}개 폴더 · {gallery_cols}열"),
                PlaylistView::Thumbnail => format!("{queue_len}곡 · {folder_count}앨범"),
                PlaylistView::Masonry => format!("{folder_count}개 폴더 · {masonry_cols}열"),
            },
        };
        let content: AnyElement = if queue_len == 0 {
            div()
                .flex_1()
                .min_h(px(0.))
                .p(px(14.))
                .text_size(px(12.))
                .text_color(c(p.muted))
                .child(
                    "재생목록이 비어 있습니다. 라이브러리에서 곡을 클릭하거나 끌어다 놓아 추가하세요.",
                )
                .into_any_element()
        } else if visible.is_empty() {
            let (title, hint) = queue_empty_message(&query, only_colored);
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(4.))
                .p(px(14.))
                .child(div().text_size(px(12.)).text_color(c(p.muted)).child(title))
                .when_some(hint, |el, hint| {
                    el.child(div().text_size(px(10.5)).text_color(c(p.dim)).child(hint))
                })
                .into_any_element()
        } else {
            // Tauri parity: while a query is active the selected view stays
            // active with the same folder groups, restricted to matching
            // tracks, and every group is shown expanded (`isGroupCollapsed`
            // ignores the collapse state while filtering text only; the
            // colored-only filter keeps the stored collapse state).
            match view {
                PlaylistView::List => self.queue_list_view(&groups, searching, cx),
                PlaylistView::Gallery => self.queue_gallery_view(&groups, gallery_tile, cx),
                PlaylistView::Thumbnail => self.queue_thumb_view(&groups, searching, cx),
                PlaylistView::Masonry => {
                    self.queue_masonry_view(&groups, masonry_cols, masonry_col, cx)
                }
            }
        };
        v_flex()
            .id("queue-panel")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .rounded(px(14.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .on_drop(cx.listener(|this, drag: &LibraryDrag, window, cx| {
                this.add_library_drag_to_playlist(drag, window, cx);
            }))
            .child(
                h_flex()
                    .flex_none()
                    .px(px(12.))
                    .py(px(8.))
                    .gap(px(8.))
                    .items_center()
                    .border_b_1()
                    .border_color(c(p.border_soft))
                    .child(
                        Icon::new(IconName::ListMusic)
                            .size(px(13.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child("재생목록"),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(counts),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(px(188.))
                            .flex_none()
                            .rounded(px(8.))
                            .bg(c(p.cover_bg))
                            .border_1()
                            .border_color(if searching {
                                c(p.accent)
                            } else {
                                c(p.border_soft)
                            })
                            .child(Input::new(&self.queue_search).cleanable(true)),
                    )
                    .child(self.queue_icon_button(
                        "queue-color-filter-btn",
                        IconName::Palette,
                        only_colored,
                        cx,
                        |this, _window, cx| this.toggle_queue_colored_filter(cx),
                    ))
                    .child(self.queue_icon_button(
                        "queue-sort-btn",
                        IconName::ArrowUpDown,
                        self.queue_sort_open,
                        cx,
                        |this, _window, cx| this.toggle_queue_sort_menu(cx),
                    ))
                    .child(self.queue_icon_button(
                        "smart-btn",
                        IconName::Bookmark,
                        self.smart_menu_open,
                        cx,
                        |this, _window, cx| this.toggle_smart_menu(cx),
                    ))
                    .child(self.playlist_view_button(
                        PlaylistView::List,
                        IconName::List,
                        "리스트형",
                        view,
                        cx,
                    ))
                    .child(self.playlist_view_button(
                        PlaylistView::Gallery,
                        IconName::LayoutGrid,
                        "갤러리",
                        view,
                        cx,
                    ))
                    .child(self.playlist_view_button(
                        PlaylistView::Thumbnail,
                        IconName::GalleryHorizontal,
                        "섬네일 리스트",
                        view,
                        cx,
                    ))
                    .child(self.playlist_view_button(
                        PlaylistView::Masonry,
                        IconName::Columns3,
                        "메이슨리",
                        view,
                        cx,
                    ))
                    .child(self.queue_icon_button(
                        "queue-menu-btn",
                        IconName::Ellipsis,
                        self.queue_menu_open,
                        cx,
                        |this, window, cx| this.toggle_queue_menu(window, cx),
                    )),
            )
            .child(content)
            .when(self.queue_menu_open, |el| {
                el.child(self.render_queue_menu(cx))
            })
            .when(self.queue_sort_open, |el| {
                el.child(self.render_queue_sort_menu(cx))
            })
            .when(self.smart_menu_open, |el| {
                el.child(self.render_smart_menu(cx))
            })
    }

    fn render_queue_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let m3u_paths = self.state.m3u_paths.clone();
        let mut saved_rows: Vec<AnyElement> = Vec::new();
        if m3u_paths.is_empty() {
            saved_rows.push(
                div()
                    .px(px(2.))
                    .py(px(4.))
                    .text_size(px(10.5))
                    .text_color(c(p.dim))
                    .child("저장하거나 연 M3U 파일이 없습니다.")
                    .into_any_element(),
            );
        }
        for path in m3u_paths.iter().take(12) {
            let path_owned = path.clone();
            let file_name = std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            let dir = std::path::Path::new(path)
                .parent()
                .map(|dir| dir.to_string_lossy().to_string())
                .unwrap_or_default();
            saved_rows.push(
                div()
                    .id(SharedString::from(format!("m3u-saved-{path}")))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.panel)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.import_m3u_path(&path_owned, window, cx);
                    }))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child(file_name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.))
                                    .text_color(c(p.dim))
                                    .child(dir),
                            ),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .absolute()
            .top(px(40.))
            .right(px(8.))
            .w(px(340.))
            .p(px(10.))
            .gap(px(8.))
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(c(p.accent))
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::ListMusic)
                            .size(px(13.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(p.text))
                            .child("M3U 재생목록"),
                    )
                    .child(
                        div()
                            .id("queue-menu-close")
                            .size(px(20.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.panel)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.queue_menu_open = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X).size(px(12.)).text_color(c(p.muted))),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("M3U 파일 경로 (저장 대상 / 열 파일)"),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .bg(c(p.panel))
                            .child(Input::new(&self.m3u_input).cleanable(false)),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(self.editor_action_button(
                                "m3u-export".to_string(),
                                "M3U 저장",
                                true,
                                cx,
                                |this, cx| this.export_queue_m3u(cx),
                            ))
                            .child(self.editor_action_button_window(
                                "m3u-browse-save".to_string(),
                                "저장 위치…",
                                false,
                                cx,
                                |this, window, cx| this.m3u_browse_export(window, cx),
                            ))
                            .child(self.editor_action_button_window(
                                "m3u-import".to_string(),
                                "M3U 열기",
                                false,
                                cx,
                                |this, window, cx| this.import_queue_m3u(window, cx),
                            ))
                            .child(self.editor_action_button_window(
                                "m3u-browse-open".to_string(),
                                "파일 찾기…",
                                false,
                                cx,
                                |this, window, cx| this.m3u_browse_import(window, cx),
                            )),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("저장한 M3U 파일 (클릭하여 열기)"),
                    )
                    .child(
                        v_flex()
                            .id("m3u-saved-scroll")
                            .gap(px(1.))
                            .when(m3u_paths.len() > 5, |el| {
                                el.max_h(px(150.)).overflow_y_scroll()
                            })
                            .children(saved_rows),
                    ),
            )
            .into_any_element()
    }

    fn queue_list_view(
        &self,
        groups: &[(String, String, Vec<(usize, Track)>)],
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (key, label, items) in groups {
            // Search results always expand every matching folder (Tauri's
            // `isGroupCollapsed` ignores the collapse state while filtering);
            // clicking a header still toggles the stored state for later.
            let collapsed = !searching && self.collapsed_queue.contains(key);
            let total_ms: u64 = items.iter().map(|(_, track)| track.duration_ms).sum();
            let has_current = self
                .state
                .current_index
                .is_some_and(|current| items.iter().any(|(index, _)| *index == current));
            let key_click = key.clone();
            let key_drop_folder = key.clone();
            let key_remove = key.clone();
            let label_drag = label.clone();
            let label_remove = label.clone();
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("queue-folder-{key}")))
                    .mx(px(6.))
                    .mt(px(2.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .py(px(6.))
                    .gap(px(7.))
                    .items_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.panel_alt)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.toggle_queue_folder(&key_click, cx);
                    }))
                    .on_drag(
                        QueueFolderDrag {
                            key: key.clone(),
                            label: label_drag,
                        },
                        move |drag, _position, _window, cx| {
                            cx.new(|_| {
                                DragPreview::new(
                                    format!("▸ {}", drag.label),
                                    c(p.panel_alt),
                                    c(p.accent),
                                    c(p.text),
                                )
                            })
                        },
                    )
                    .on_drop::<QueueFolderDrag>(cx.listener(
                        move |this, drag: &QueueFolderDrag, window, cx| {
                            this.move_queue_folder(&drag.key, &key_drop_folder, window, cx);
                        },
                    ))
                    .drag_over::<QueueFolderDrag>(move |style, _drag, _window, _cx| {
                        style.bg(drop_bg)
                    })
                    .child(
                        div()
                            .w(px(10.))
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(if collapsed { "▸" } else { "▾" }),
                    )
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(12.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(title_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if has_current {
                                c(p.accent)
                            } else {
                                title_color
                            })
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(format!("{}곡 · {}", items.len(), format_time(total_ms))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("queue-folder-remove-{key}")))
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.cover_bg)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_remove_queue_folder(
                                    &key_remove,
                                    &label_remove,
                                    window,
                                    cx,
                                );
                            }))
                            .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.dim))),
                    )
                    .into_any_element(),
            );
            if collapsed {
                continue;
            }
            for (index, track) in items {
                let active = self.state.current_index == Some(*index);
                rows.push(self.queue_list_row(*index, track, active, cx));
            }
        }
        div()
            .id("queue-list-scroll")
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .py(px(5.))
            .children(rows)
            .into_any_element()
    }

    fn queue_list_row(
        &self,
        index: usize,
        track: &Track,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let track_color = parse_css_color(&look.track_color).unwrap_or(c(p.text));
        let track_size = look.track_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let title = track.title.clone();
        let title_remove = track.title.clone();
        let drag_target_folder = track.folder_key.clone();
        let time = format_time(track.duration_ms);
        let menu_track = track.clone();
        let (custom_bg, dark_ink) = self.track_row_custom(&track.id, active);
        let has_custom_bg = custom_bg.is_some();
        let track_color = if dark_ink { c(0x18202a) } else { track_color };
        let ink_muted = if dark_ink { c(0x2c3542) } else { c(p.muted) };
        let ink_dim = if dark_ink { c(0x3d4755) } else { c(p.dim) };
        h_flex()
            .id(SharedString::from(format!("queue-row-{index}")))
            .mx(px(4.))
            .rounded(px(7.))
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active && !has_custom_bg, |el| {
                el.hover(|style| style.bg(c(p.panel_alt)))
            })
            .when_some(custom_bg, |el, bg| el.bg(bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_track_menu(
                        &menu_track,
                        TrackMenuSource::Queue,
                        Some(index),
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        window,
                        cx,
                    );
                }),
            )
            .on_drag(
                QueueTrackDrag {
                    index,
                    folder_key: track.folder_key.clone(),
                    label: title,
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("♪ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .on_drop::<QueueTrackDrag>(cx.listener(
                move |this, drag: &QueueTrackDrag, window, cx| {
                    this.move_queue_track(drag.index, index, window, cx);
                },
            ))
            .drag_over::<QueueTrackDrag>(move |style, drag, _window, _cx| {
                if drag.folder_key == drag_target_folder {
                    style.bg(drop_bg)
                } else {
                    style
                }
            })
            .child(
                h_flex()
                    .id(SharedString::from(format!("queue-row-play-{index}")))
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(10.))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_queue_index(index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(24.))
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(if active { c(p.accent) } else { ink_dim })
                            .child(if active {
                                "▶".to_string()
                            } else {
                                format!("{:02}", index + 1)
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(track_size))
                            .text_color(if active { c(p.accent) } else { track_color })
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .w(px(170.))
                            .flex_none()
                            .truncate()
                            .text_size(px((track_size - 1.0).max(8.5)))
                            .text_color(ink_muted)
                            .child(track.artist.clone().unwrap_or_else(|| "—".to_string())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(ink_dim)
                            .child(time),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("queue-row-remove-{index}")))
                    .flex_none()
                    .mr(px(6.))
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.cover_bg)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.request_remove_queue_track(index, &title_remove, window, cx);
                    }))
                    .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.dim))),
            )
            .into_any_element()
    }

    fn queue_folder_card(
        &self,
        key: &str,
        label: &str,
        items: &[(usize, Track)],
        card_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let cover = items.iter().find_map(|(_, track)| track.cover_path.clone());
        let image = self.cover_for_path(cover.as_deref());
        let total_ms: u64 = items.iter().map(|(_, track)| track.duration_ms).sum();
        let has_current = self
            .state
            .current_index
            .is_some_and(|current| items.iter().any(|(index, _)| *index == current));
        let first_index = items.first().map(|(index, _)| *index).unwrap_or(0);
        let key_cover = key.to_string();
        let key_drop_folder = key.to_string();
        let key_remove = key.to_string();
        let label_drag = label.to_string();
        let label_remove = label.to_string();
        let cover_el: AnyElement = match image {
            Some(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c(p.cover_bg))
                .child(
                    Icon::new(IconName::Music2)
                        .size(px(34.))
                        .text_color(c(p.dim)),
                )
                .into_any_element(),
        };
        let track_rows: Vec<AnyElement> = items
            .iter()
            .map(|(index, track)| {
                let active = self.state.current_index == Some(*index);
                self.queue_compact_row(*index, track, active, cx)
            })
            .collect();
        v_flex()
            .w(px(card_width))
            .flex_none()
            .rounded(px(12.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(if has_current {
                c(p.accent)
            } else {
                c(p.border)
            })
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("queue-card-cover-{key}")))
                    .relative()
                    .w(px(card_width))
                    .h(px(card_width))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_queue_index(first_index, window, cx);
                    }))
                    .on_drag(
                        QueueFolderDrag {
                            key: key_cover,
                            label: label_drag,
                        },
                        move |drag, _position, _window, cx| {
                            cx.new(|_| {
                                DragPreview::new(
                                    format!("▸ {}", drag.label),
                                    c(p.panel_alt),
                                    c(p.accent),
                                    c(p.text),
                                )
                            })
                        },
                    )
                    .on_drop::<QueueFolderDrag>(cx.listener(
                        move |this, drag: &QueueFolderDrag, window, cx| {
                            this.move_queue_folder(&drag.key, &key_drop_folder, window, cx);
                        },
                    ))
                    .drag_over::<QueueFolderDrag>(move |style, _drag, _window, _cx| {
                        style.bg(drop_bg)
                    })
                    .child(cover_el)
                    .child(div().absolute().inset_0().bg(c(p.bg).opacity(0.18)))
                    .child(
                        div()
                            .absolute()
                            .left(px(10.))
                            .bottom(px(10.))
                            .size(px(38.))
                            .rounded_full()
                            .bg(c(p.bg).opacity(0.78))
                            .border_1()
                            .border_color(c(p.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Play)
                                    .size(px(18.))
                                    .text_color(c(p.accent)),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .right(px(9.))
                            .bottom(px(9.))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(c(p.bg).opacity(0.82))
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(format!("{}곡", items.len())),
                    ),
            )
            .child(
                h_flex()
                    .px(px(10.))
                    .pt(px(7.))
                    .pb(px(4.))
                    .gap(px(6.))
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(title_size))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if has_current {
                                        c(p.accent)
                                    } else {
                                        title_color
                                    })
                                    .child(label.to_string()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.5))
                                    .text_color(c(p.dim))
                                    .child(format!(
                                        "{} · {}곡",
                                        format_time(total_ms),
                                        items.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("queue-card-remove-{key}")))
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(c(p.cover_bg)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.request_remove_queue_folder(
                                    &key_remove,
                                    &label_remove,
                                    window,
                                    cx,
                                );
                            }))
                            .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.muted))),
                    ),
            )
            .child(
                v_flex()
                    .px(px(6.))
                    .pb(px(7.))
                    .gap(px(1.))
                    .children(track_rows),
            )
            .into_any_element()
    }

    fn queue_compact_row(
        &self,
        index: usize,
        track: &Track,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let track_color = parse_css_color(&look.track_color).unwrap_or(c(p.text));
        let track_size = look.track_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let title = track.title.clone();
        let title_remove = track.title.clone();
        let drag_target_folder = track.folder_key.clone();
        let time = format_time(track.duration_ms);
        let menu_track = track.clone();
        let (custom_bg, dark_ink) = self.track_row_custom(&track.id, active);
        let has_custom_bg = custom_bg.is_some();
        let track_color = if dark_ink { c(0x18202a) } else { track_color };
        let ink_dim = if dark_ink { c(0x3d4755) } else { c(p.dim) };
        h_flex()
            .id(SharedString::from(format!("queue-card-row-{index}")))
            .rounded(px(6.))
            .when(active, |el| el.bg(c(p.panel)))
            .when(!active && !has_custom_bg, |el| {
                el.hover(|style| style.bg(c(p.panel)))
            })
            .when_some(custom_bg, |el, bg| el.bg(bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_track_menu(
                        &menu_track,
                        TrackMenuSource::Queue,
                        Some(index),
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        window,
                        cx,
                    );
                }),
            )
            .on_drag(
                QueueTrackDrag {
                    index,
                    folder_key: track.folder_key.clone(),
                    label: title,
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("♪ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .on_drop::<QueueTrackDrag>(cx.listener(
                move |this, drag: &QueueTrackDrag, window, cx| {
                    this.move_queue_track(drag.index, index, window, cx);
                },
            ))
            .drag_over::<QueueTrackDrag>(move |style, drag, _window, _cx| {
                if drag.folder_key == drag_target_folder {
                    style.bg(drop_bg)
                } else {
                    style
                }
            })
            .child(
                h_flex()
                    .id(SharedString::from(format!("queue-card-row-play-{index}")))
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(6.))
                    .py(px(4.))
                    .gap(px(6.))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_queue_index(index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(if active { c(p.accent) } else { ink_dim })
                            .child(if active { "▶" } else { "♪" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(track_size))
                            .text_color(if active { c(p.accent) } else { track_color })
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(ink_dim)
                            .child(time),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("queue-card-row-remove-{index}")))
                    .flex_none()
                    .size(px(20.))
                    .mr(px(2.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.cover_bg)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.request_remove_queue_track(index, &title_remove, window, cx);
                    }))
                    .child(Icon::new(IconName::X).size(px(10.)).text_color(c(p.dim))),
            )
            .into_any_element()
    }

    fn queue_gallery_view(
        &self,
        groups: &[(String, String, Vec<(usize, Track)>)],
        tile: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cards: Vec<AnyElement> = groups
            .iter()
            .map(|(key, label, items)| self.queue_folder_card(key, label, items, tile, cx))
            .collect();
        div()
            .id("queue-gallery-scroll")
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .items_start()
                    .children(cards),
            )
            .into_any_element()
    }

    fn queue_masonry_view(
        &self,
        groups: &[(String, String, Vec<(usize, Track)>)],
        cols: usize,
        col_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = cols.max(1);
        let mut columns: Vec<(f32, Vec<usize>)> = vec![(0.0, Vec::new()); cols];
        for (index, (_, _, items)) in groups.iter().enumerate() {
            let height = col_width + 52.0 + items.len() as f32 * 27.0;
            let best = columns
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    a.1.0
                        .partial_cmp(&b.1.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(index, _)| index)
                .unwrap_or(0);
            columns[best].0 += height + 12.0;
            columns[best].1.push(index);
        }
        let column_els: Vec<AnyElement> = columns
            .into_iter()
            .filter(|(_, indices)| !indices.is_empty())
            .map(|(_, indices)| {
                let cards: Vec<AnyElement> = indices
                    .into_iter()
                    .filter_map(|index| groups.get(index))
                    .map(|(key, label, items)| {
                        self.queue_folder_card(key, label, items, col_width, cx)
                    })
                    .collect();
                v_flex()
                    .flex_none()
                    .w(px(col_width))
                    .gap(px(12.))
                    .children(cards)
                    .into_any_element()
            })
            .collect();
        div()
            .id("queue-masonry-scroll")
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .child(h_flex().gap(px(12.)).items_start().children(column_els))
            .into_any_element()
    }

    fn queue_thumb_view(
        &self,
        groups: &[(String, String, Vec<(usize, Track)>)],
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let title_color = parse_css_color(&look.title_color).unwrap_or(c(p.text));
        let title_size = look.title_size;
        let track_size = look.track_size;
        let card_height = (70.0 * (look.thumbnail_scale / 100.0))
            .clamp(46.0, 112.0)
            .round();
        let drop_bg = c(p.accent).opacity(0.16);
        let mut sections: Vec<AnyElement> = Vec::new();
        for (key, label, items) in groups {
            // Matching folders stay expanded while searching (Tauri parity).
            let collapsed = !searching && self.collapsed_queue.contains(key);
            let total_ms: u64 = items.iter().map(|(_, track)| track.duration_ms).sum();
            let has_current = self
                .state
                .current_index
                .is_some_and(|current| items.iter().any(|(index, _)| *index == current));
            let cover = items.iter().find_map(|(_, track)| track.cover_path.clone());
            let image = self.cover_for_path(cover.as_deref());
            let key_click = key.clone();
            let key_drop_folder = key.clone();
            let key_remove = key.clone();
            let label_drag = label.clone();
            let label_remove = label.clone();
            let bg: AnyElement = match image {
                Some(image) => img(image)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .absolute()
                    .inset_0()
                    .bg(c(p.cover_bg))
                    .into_any_element(),
            };
            let mut children: Vec<AnyElement> = Vec::new();
            children.push(
                div()
                    .id(SharedString::from(format!("queue-thumb-head-{key}")))
                    .relative()
                    .w_full()
                    .flex_none()
                    .h(px(card_height))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.toggle_queue_folder(&key_click, cx);
                    }))
                    .on_drag(
                        QueueFolderDrag {
                            key: key.clone(),
                            label: label_drag,
                        },
                        move |drag, _position, _window, cx| {
                            cx.new(|_| {
                                DragPreview::new(
                                    format!("▸ {}", drag.label),
                                    c(p.panel_alt),
                                    c(p.accent),
                                    c(p.text),
                                )
                            })
                        },
                    )
                    .on_drop::<QueueFolderDrag>(cx.listener(
                        move |this, drag: &QueueFolderDrag, window, cx| {
                            this.move_queue_folder(&drag.key, &key_drop_folder, window, cx);
                        },
                    ))
                    .drag_over::<QueueFolderDrag>(move |style, _drag, _window, _cx| {
                        style.bg(drop_bg)
                    })
                    .child(bg)
                    .child(div().absolute().inset_0().bg(c(p.bg).opacity(0.66)))
                    .child(
                        h_flex()
                            .relative()
                            .px(px(12.))
                            .py(px(9.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(p.text))
                                    .child(if collapsed { "▸" } else { "▾" }),
                            )
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(px(13.))
                                    .text_color(c(p.accent)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(title_size))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(title_color)
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .font(palette_mono_font(&p))
                                    .text_size(px((track_size - 2.0).max(8.0)))
                                    .text_color(c(p.muted))
                                    .child(format!(
                                        "{}곡 · {}",
                                        items.len(),
                                        format_time(total_ms)
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("queue-thumb-remove-{key}")))
                                    .size(px(22.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(c(p.bg).opacity(0.55))
                                    .hover(|style| style.bg(c(p.cover_bg)))
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.request_remove_queue_folder(
                                                &key_remove,
                                                &label_remove,
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                    .child(
                                        Icon::new(IconName::X).size(px(11.)).text_color(c(p.muted)),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
            if !collapsed {
                for (index, track) in items {
                    let active = self.state.current_index == Some(*index);
                    children.push(self.queue_thumb_row(*index, track, active, cx));
                }
            }
            sections.push(
                v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(c(p.panel_alt))
                    .border_1()
                    .border_color(if has_current {
                        c(p.accent)
                    } else {
                        c(p.border)
                    })
                    .children(children)
                    .into_any_element(),
            );
        }
        div()
            .id("queue-thumb-scroll")
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll()
            .px(px(10.))
            .py(px(8.))
            .child(v_flex().gap(px(8.)).children(sections))
            .into_any_element()
    }

    fn queue_thumb_row(
        &self,
        index: usize,
        track: &Track,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let look = self
            .state
            .appearance
            .for_scope(AppearanceScope::Playlist)
            .clone();
        let track_color = parse_css_color(&look.track_color).unwrap_or(c(p.text));
        let track_size = look.track_size;
        let drop_bg = c(p.accent).opacity(0.16);
        let title = track.title.clone();
        let title_remove = track.title.clone();
        let drag_target_folder = track.folder_key.clone();
        let time = format_time(track.duration_ms);
        let menu_track = track.clone();
        let (custom_bg, dark_ink) = self.track_row_custom(&track.id, active);
        let has_custom_bg = custom_bg.is_some();
        let track_color = if dark_ink { c(0x18202a) } else { track_color };
        let ink_muted = if dark_ink { c(0x2c3542) } else { c(p.muted) };
        let ink_dim = if dark_ink { c(0x3d4755) } else { c(p.dim) };
        h_flex()
            .id(SharedString::from(format!("queue-thumb-row-{index}")))
            .w_full()
            .when(active, |el| el.bg(c(p.panel)))
            .when(!active && !has_custom_bg, |el| {
                el.hover(|style| style.bg(c(p.panel)))
            })
            .when_some(custom_bg, |el, bg| el.bg(bg))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_track_menu(
                        &menu_track,
                        TrackMenuSource::Queue,
                        Some(index),
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        window,
                        cx,
                    );
                }),
            )
            .on_drag(
                QueueTrackDrag {
                    index,
                    folder_key: track.folder_key.clone(),
                    label: title,
                },
                move |drag, _position, _window, cx| {
                    cx.new(|_| {
                        DragPreview::new(
                            format!("♪ {}", drag.label),
                            c(p.panel_alt),
                            c(p.accent),
                            c(p.text),
                        )
                    })
                },
            )
            .on_drop::<QueueTrackDrag>(cx.listener(
                move |this, drag: &QueueTrackDrag, window, cx| {
                    this.move_queue_track(drag.index, index, window, cx);
                },
            ))
            .drag_over::<QueueTrackDrag>(move |style, drag, _window, _cx| {
                if drag.folder_key == drag_target_folder {
                    style.bg(drop_bg)
                } else {
                    style
                }
            })
            .child(
                h_flex()
                    .id(SharedString::from(format!("queue-thumb-row-play-{index}")))
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(10.))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_queue_index(index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(24.))
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(if active { c(p.accent) } else { ink_dim })
                            .child(if active {
                                "▶".to_string()
                            } else {
                                format!("{:02}", index + 1)
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(track_size))
                                    .text_color(if active { c(p.accent) } else { track_color })
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px((track_size - 2.0).max(8.0)))
                                    .text_color(ink_muted)
                                    .child(
                                        track
                                            .artist
                                            .clone()
                                            .unwrap_or_else(|| "알 수 없는 아티스트".to_string()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .text_color(ink_dim)
                            .child(time),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "queue-thumb-row-remove-{index}"
                    )))
                    .flex_none()
                    .mr(px(8.))
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(c(p.cover_bg)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.request_remove_queue_track(index, &title_remove, window, cx);
                    }))
                    .child(Icon::new(IconName::X).size(px(11.)).text_color(c(p.dim))),
            )
            .into_any_element()
    }

    fn render_themes(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let active = self.theme_idx;
        let saved = self.saved_theme_idx;
        let previewing = active != saved || self.theme_mix_preview.is_some();
        let active_theme = *self.palette();
        let saved_theme = self.themes.get(saved).copied().unwrap_or(p);
        let mut cards = Vec::with_capacity(self.themes.len() + 1);
        if let Some(mixed) = self.theme_mix_preview.as_ref() {
            cards.push(self.mix_preview_card(mixed));
        }
        let cards = cards
            .into_iter()
            .chain(self.themes.iter().enumerate().map(|(index, theme)| {
                self.theme_card(index, theme, active, saved, cx)
                    .into_any_element()
            }))
            .collect::<Vec<_>>();
        let theme_count = self.themes.len();
        let user_count = theme_count.saturating_sub(5);
        let themes_dir = self.themes_dir.display().to_string();
        let footer = if self.theme_warnings.is_empty() {
            format!(
                "내장 5종 + 사용자 {user_count}종 · JSON 복사/가져오기 · 원격 갤러리({remote_env}) · {themes_dir}",
                remote_env = remote_themes::THEME_INDEX_ENV,
            )
        } else {
            format!(
                "테마 {theme_count}개 · 경고 {}개: {}",
                self.theme_warnings.len(),
                self.theme_warnings.join(" / ")
            )
        };

        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(c(p.panel_alt))
            .p(px(18.))
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("Theme Gallery"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(p.muted))
                                    .child(
                                        "Glint 스타일: 코드 없는 테마 JSON · Try on으로 미리 입어보고 Keep it으로 유지, Take it off로 되돌립니다. 두 테마를 섞거나 Momsory·VS Code·Windows Terminal 테마 JSON을 가져올 수 있습니다.",
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(
                                Button::new("theme-import")
                                    .secondary()
                                    .icon(IconName::ClipboardPaste)
                                    .label("JSON 가져오기")
                                    .tooltip(
                                        "클립보드의 테마 JSON(Momsory · VS Code 색 테마 · Windows Terminal 색상 구성표)을 검증해 내 테마 폴더에 추가하고 바로 입어봅니다",
                                    )
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.import_theme_clipboard(cx);
                                    })),
                            )
                            .child(
                                Button::new("theme-import-file")
                                    .secondary()
                                    .icon(IconName::FolderOpen)
                                    .label("파일 가져오기")
                                    .tooltip(
                                        "테마 JSON 파일(Momsory · VS Code 색 테마 · Windows Terminal 색상 구성표)을 골라 검증·추가하고 바로 입어봅니다",
                                    )
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.import_theme_file(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("theme-export-file")
                                    .secondary()
                                    .icon(IconName::FileDown)
                                    .label("JSON 저장")
                                    .tooltip(
                                        "현재 화면의 테마(미리보기 중인 Mix Try on 포함)를 테마 JSON 파일로 저장합니다",
                                    )
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.export_theme_file(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("theme-reload")
                                    .secondary()
                                    .icon(IconName::RefreshCw)
                                    .label("테마 새로고침")
                                    .tooltip(format!(
                                        "{themes_dir} 의 *.json 테마를 다시 불러옵니다"
                                    ))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.reload_themes(cx);
                                    })),
                            ),
                    ),
            )
            .child(self.theme_mix_panel(cx))
            .when(previewing, |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .gap(px(10.))
                        .items_center()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(10.))
                        .bg(c(active_theme.panel))
                        .border_1()
                        .border_color(c(active_theme.accent))
                        .child(
                            Icon::new(IconName::Palette)
                                .size(px(16.))
                                .text_color(c(active_theme.accent)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(active_theme.text))
                                        .child(format!(
                                            "{} 중: {}",
                                            if self.theme_mix_preview.is_some() {
                                                "Mix Try on"
                                            } else {
                                                "Try on"
                                            },
                                            active_theme.name
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(active_theme.muted))
                                        .child("아직 저장되지 않았습니다. Keep it을 누르면 다음 실행에도 유지됩니다."),
                                ),
                        )
                        .child(
                            Button::new("theme-keep")
                                .primary()
                                .icon(IconName::Check)
                                .label("Keep it")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.keep_theme(cx);
                                })),
                        )
                        .child(
                            Button::new("theme-take-off")
                                .secondary()
                                .icon(IconName::X)
                                .label("Take it off")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.take_off_theme(cx);
                                })),
                        ),
                )
            })
            .when(!previewing, |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .items_center()
                        .px(px(4.))
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(13.))
                                .text_color(c(p.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c(p.muted))
                                .child(format!(
                                    "저장된 테마: {} ({}) — 다른 테마를 눌러 Try on 해보세요.",
                                    saved_theme.name, saved_theme.id
                                )),
                        ),
                )
            })
            .child(
                div()
                    .id("theme-gallery-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(14.))
                            .items_start()
                            .child(self.remote_themes_section(cx))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(14.))
                                    .items_start()
                                    .children(cards),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .items_center()
                    .px(px(4.))
                    .child(
                        Icon::new(IconName::Store)
                            .size(px(13.))
                            .text_color(c(p.dim)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.))
                            .text_color(if self.theme_warnings.is_empty() {
                                c(p.dim)
                            } else {
                                c(p.accent_alt)
                            })
                            .child(footer),
                    ),
            )
    }

    fn remote_themes_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let gallery = &self.remote_gallery;
        let total = gallery.entries.len();
        let filtered = sort_remote_themes(
            &gallery.entries,
            filter_remote_themes(&gallery.entries, &gallery.query, gallery.mode),
            gallery.sort,
        );
        let shown = gallery.visible.min(filtered.len());
        let remaining = filtered.len().saturating_sub(shown);
        let filtering = !gallery.query.trim().is_empty() || gallery.mode.is_some();
        let installed_ids: Vec<String> = self
            .themes
            .iter()
            .filter(|theme| !is_builtin_theme(theme.id))
            .map(|theme| theme.id.to_string())
            .collect();
        let cards: Vec<AnyElement> = filtered
            .iter()
            .take(gallery.visible)
            .map(|&index| {
                let entry = &gallery.entries[index];
                let installed = installed_ids.iter().any(|id| id == &entry.id);
                self.remote_theme_card(index, entry, installed, cx)
            })
            .collect();
        let body: AnyElement = if !cards.is_empty() {
            v_flex()
                .gap(px(8.))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .items_start()
                        .children(cards),
                )
                .when(remaining > 0, |el| {
                    el.child(
                        Button::new("remote-themes-more")
                            .secondary()
                            .compact()
                            .label(format!("더 보기 ({remaining}개 남음)"))
                            .tooltip("다음 원격 테마 카드 묶음을 표시합니다")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.remote_gallery.visible += REMOTE_PAGE_SIZE;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element()
        } else if total > 0 && gallery.loaded && gallery.error.is_none() && filtering {
            div()
                .text_size(px(11.))
                .text_color(c(p.muted))
                .child(format!(
                    "검색·필터와 일치하는 원격 테마가 없습니다 (전체 {total}개)."
                ))
                .into_any_element()
        } else {
            div()
                .text_size(px(11.))
                .text_color(c(p.muted))
                .child(if gallery.loaded && gallery.error.is_none() {
                    "원격 인덱스에 등록된 테마가 없습니다."
                } else {
                    "‘원격 새로고침’을 누르면 인덱스를 받아오고, 성공한 인덱스는 캐시되어 오프라인에서도 표시됩니다."
                })
                .into_any_element()
        };
        // Search box + mode chips + shown counts (paging resets to one page
        // whenever the query or chip changes).
        let chip = |label: &str, active: bool, target: Option<&'static str>| -> AnyElement {
            div()
                .id(SharedString::from(format!(
                    "remote-theme-mode-{}",
                    target.unwrap_or("all")
                )))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(999.))
                .cursor_pointer()
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .when(active, |el| el.bg(c(p.accent)).text_color(c(p.cover_bg)))
                .when(!active, |el| {
                    el.bg(c(p.control))
                        .text_color(c(p.muted))
                        .hover(|style| style.text_color(c(p.text)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.remote_gallery.mode = target;
                    this.remote_gallery.visible = REMOTE_PAGE_SIZE;
                    cx.notify();
                }))
                .child(label.to_string())
                .into_any_element()
        };
        let filter_row = h_flex()
            .gap(px(5.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .w(px(180.))
                    .flex_none()
                    .rounded(px(8.))
                    .bg(c(p.cover_bg))
                    .border_1()
                    .border_color(if filtering {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .child(Input::new(&self.remote_theme_filter).cleanable(true)),
            )
            .child(chip("전체", gallery.mode.is_none(), None))
            .child(chip("dark", gallery.mode == Some("dark"), Some("dark")))
            .child(chip("light", gallery.mode == Some("light"), Some("light")))
            .child(chip(
                "system",
                gallery.mode == Some("system"),
                Some("system"),
            ))
            .child(
                div()
                    .id("remote-themes-sort")
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(if gallery.sort == RemoteSort::Default {
                        c(p.border_soft)
                    } else {
                        c(p.accent)
                    })
                    .cursor_pointer()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if gallery.sort == RemoteSort::Default {
                        c(p.muted)
                    } else {
                        c(p.accent)
                    })
                    .hover(|style| style.text_color(c(p.text)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.remote_gallery.sort = this.remote_gallery.sort.next();
                        this.remote_gallery.visible = REMOTE_PAGE_SIZE;
                        cx.notify();
                    }))
                    .child(format!("정렬: {}", gallery.sort.label())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child(if filtering {
                        format!("{shown} / {}개 표시 · 전체 {total}개", filtered.len())
                    } else if total > shown {
                        format!("{total}개 중 {shown}개 표시")
                    } else {
                        format!("{total}개")
                    }),
            );
        let status_line: AnyElement = if let Some(error) = gallery.error.as_ref() {
            h_flex()
                .gap(px(6.))
                .items_start()
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(13.))
                        .text_color(c(p.accent_alt)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(10.5))
                        .text_color(c(p.accent_alt))
                        .child(error.clone()),
                )
                .into_any_element()
        } else if let Some(status) = gallery.status.as_ref() {
            div()
                .text_size(px(10.5))
                .text_color(c(p.muted))
                .child(status.clone())
                .into_any_element()
        } else {
            div()
                .text_size(px(10.5))
                .text_color(c(p.dim))
                .child(format!(
                    "인덱스 URL: {} · 다른 서버를 쓰려면 {} 환경 변수를 설정하세요",
                    gallery.index_url,
                    remote_themes::THEME_INDEX_ENV
                ))
                .into_any_element()
        };
        v_flex()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Store)
                            .size(px(15.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child("원격 테마 갤러리"),
                    )
                    .when(gallery.from_cache, |el| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(999.))
                                .bg(c(p.accent_alt))
                                .text_size(px(9.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(p.bg))
                                .child("캐시"),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(gallery.index_url.clone()),
                    )
                    .child(
                        Button::new("remote-themes-refresh")
                            .secondary()
                            .compact()
                            .icon(IconName::RefreshCw)
                            .loading(gallery.loading)
                            .label(if gallery.loading {
                                "불러오는 중…"
                            } else {
                                "원격 새로고침"
                            })
                            .tooltip(format!(
                                "{} (또는 기본 GitHub Pages 주소)에서 index.json을 받아 테마 목록을 갱신합니다",
                                remote_themes::THEME_INDEX_ENV
                            ))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.refresh_remote_themes(cx);
                            })),
                    )
                    .when(gallery.loading, |el| {
                        el.child(
                            Button::new("remote-themes-cancel")
                                .secondary()
                                .compact()
                                .label("취소")
                                .tooltip("진행 중인 원격 테마 인덱스 요청을 취소합니다")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.cancel_refresh_remote_themes(cx);
                                })),
                        )
                    }),
            )
            .child(status_line)
            .child(filter_row)
            .child(body)
            .into_any_element()
    }

    fn remote_theme_card(
        &self,
        index: usize,
        entry: &RemoteThemeEntry,
        installed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let id_click = entry.id.clone();
        let installing = self.remote_gallery.installing.as_deref() == Some(entry.id.as_str());
        let preview = entry
            .preview
            .as_ref()
            .map(|preview| remote_theme_preview(preview, &p));
        let meta = if entry.author.is_empty() {
            entry.id.clone()
        } else {
            format!("{} · {}", entry.id, entry.author)
        };
        let detail = if entry.version.is_empty() {
            entry.file.clone()
        } else {
            format!("v{} · {}", entry.version, entry.file)
        };
        let tags: Vec<AnyElement> = entry
            .tags
            .iter()
            .take(4)
            .map(|tag| {
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(c(p.control))
                    .text_size(px(9.))
                    .text_color(c(p.muted))
                    .child(tag.clone())
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w(px(262.))
            .flex_none()
            .gap(px(4.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(if installed {
                c(p.accent)
            } else {
                c(p.border_soft)
            })
            .when_some(preview, |el, preview| el.child(preview))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(entry.name.clone()),
                    )
                    .when(installed, |el| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(999.))
                                .bg(c(p.accent))
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(p.bg))
                                .child("설치됨"),
                        )
                    }),
            )
            .child(
                div()
                    .truncate()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child(meta),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(c(p.muted))
                    .child(if entry.about.is_empty() {
                        entry.name.clone()
                    } else {
                        entry.about.clone()
                    }),
            )
            .when(!tags.is_empty(), |el| {
                el.child(h_flex().gap(px(4.)).items_center().children(tags))
            })
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child(detail),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "remote-theme-install-{index}"
                                )))
                                .compact()
                                .loading(installing)
                                .when(installed, |button| button.secondary())
                                .when(!installed, |button| button.primary())
                                .label(if installing {
                                    "받는 중…"
                                } else if installed {
                                    "다시 받기"
                                } else {
                                    "받기"
                                })
                                .tooltip(if installed {
                                    "테마 파일을 다시 받아 덮어쓰고 Try on 합니다"
                                } else {
                                    "테마 파일을 받아 검증한 뒤 사용자 테마로 설치하고 Try on 합니다"
                                })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    this.install_remote_theme(&id_click, cx);
                                })),
                            )
                            .when(installing, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "remote-theme-cancel-{index}"
                                    )))
                                    .compact()
                                    .secondary()
                                    .label("취소")
                                    .tooltip(
                                        "진행 중인 테마 다운로드를 취소합니다 (아무것도 설치되지 않습니다)",
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _window, cx| {
                                            this.cancel_install_remote_theme(cx);
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn theme_card(
        &self,
        index: usize,
        theme: &Palette,
        active_index: usize,
        saved_index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let active = index == active_index;
        let saved = index == saved_index;
        let is_user = !is_builtin_theme(theme.id);
        let bundle_fonts = self.theme_bundle_fonts.get(theme.id).copied().unwrap_or(0);
        let tp = *theme;
        let preview = theme_preview(&tp);
        let button_id = SharedString::from(format!("theme-apply-{index}"));
        v_flex()
            .w(px(342.))
            .rounded(px(14.))
            .bg(c(tp.panel))
            .border_1()
            .border_color(if active { c(tp.accent) } else { c(tp.border) })
            .overflow_hidden()
            .child(preview)
            .child(
                v_flex()
                    .p(px(14.))
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(tp.text))
                                    .child(theme.name),
                            )
                            .when(saved || active, |el| {
                                let (badge, badge_color) = if saved {
                                    ("SAVED", tp.accent)
                                } else {
                                    ("TRY ON", tp.accent_alt)
                                };
                                el.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded(px(999.))
                                        .bg(c(badge_color))
                                        .text_size(px(9.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(c(tp.cover_bg))
                                        .child(badge),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(tp.muted))
                            .child(format!(
                                "by {} · {}{}",
                                theme.author,
                                theme.mode,
                                if bundle_fonts > 0 {
                                    format!(" · 번들 폰트 {bundle_fonts}개")
                                } else {
                                    String::new()
                                }
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(tp.text))
                            .child(theme.about),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_wrap()
                            .children(theme.tags.iter().map(|tag| {
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .bg(c(tp.panel_alt))
                                    .border_1()
                                    .border_color(c(tp.border_soft))
                                    .font(palette_mono_font(&tp))
                                    .text_size(px(9.5))
                                    .text_color(c(tp.muted))
                                    .child(*tag)
                            })),
                    )
                    .child(
                        h_flex()
                            .mt(px(4.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                Button::new(button_id.clone())
                                    .when(active, |button| button.primary())
                                    .when(!active, |button| button.secondary())
                                    .icon(if saved && active {
                                        IconName::Check
                                    } else {
                                        IconName::Palette
                                    })
                                    .label(if saved && active {
                                        "유지됨"
                                    } else if active {
                                        "미리보기 중"
                                    } else {
                                        "Try on"
                                    })
                                    .tooltip(if active {
                                        "미리보기 중인 테마입니다"
                                    } else {
                                        "저장하지 않고 이 테마를 입어봅니다"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.preview_theme(index, cx);
                                        },
                                    )),
                            )
                            .child(
                                Button::new(SharedString::from(format!("theme-copy-{index}")))
                                    .secondary()
                                    .compact()
                                    .icon(IconName::ClipboardCopy)
                                    .label("JSON")
                                    .tooltip(format!(
                                        "{} 테마를 Glint 형식 JSON으로 클립보드에 복사합니다",
                                        theme.name
                                    ))
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.copy_theme_json(index, cx);
                                        },
                                    )),
                            )
                            .when(is_user, |el| {
                                let confirm =
                                    self.theme_confirm_delete.as_deref() == Some(theme.id);
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "theme-delete-{index}"
                                    )))
                                    .when(confirm, |button| button.primary())
                                    .when(!confirm, |button| button.secondary())
                                    .compact()
                                    .icon(IconName::Trash)
                                    .label(if confirm { "삭제 확인" } else { "삭제" })
                                    .tooltip(if confirm {
                                        "한 번 더 누르면 사용자 테마 JSON 파일을 삭제합니다"
                                    } else {
                                        "사용자 테마 JSON 파일을 삭제합니다 (내장 테마는 삭제 불가)"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.delete_theme(index, cx);
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .font(palette_mono_font(&tp))
                            .text_size(px(9.5))
                            .text_color(c(tp.dim))
                            .child(theme.id),
                    ),
            )
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let plugins = self.state.plugins.clone();
        let enabled = plugins.iter().filter(|plugin| plugin.enabled).count();
        let cards = plugins
            .iter()
            .map(|plugin| self.plugin_card(plugin.clone(), cx).into_any_element())
            .collect::<Vec<_>>();
        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(c(p.panel_alt))
            .p(px(18.))
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("Plugin Market"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(p.muted))
                                    .child(format!(
                                        "Glint 스타일: 플러그인은 선언형 manifest(plugin.json)와 코드/WASM으로 배포합니다 · 현재 {} / {} 사용 중",
                                        enabled,
                                        plugins.len()
                                    )),
                            ),
                    )
                    .child(
                        Button::new("plugin-refresh")
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label("새로고침")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state = this.core.state();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("plugin-market-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(10.))
                            .child(self.remote_plugins_section(cx))
                            .child(
                                h_flex().gap(px(8.)).items_center().child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(p.muted))
                                        .child("설치된 플러그인 (로컬 카탈로그)"),
                                ),
                            )
                            .children(cards),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .items_center()
                    .px(px(4.))
                    .child(
                        Icon::new(IconName::Github)
                            .size(px(13.))
                            .text_color(c(p.dim)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(p.dim))
                            .child(format!(
                                "원격 플러그인 마켓: {} 환경 변수로 인덱스 URL 변경 · plugin.json + plugin ZIP을 받아 검증(SHA-256·경로·manifest·id 일치) 후 <config>/plugins/<id>/에 설치하고, 권한은 인덱스에 명시된 토큰으로 표시합니다.",
                                remote_plugins::PLUGIN_INDEX_ENV
                            )),
                    ),
            )
    }

    fn remote_plugins_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *self.palette();
        let gallery = &self.remote_plugins;
        let total = gallery.entries.len();
        let filtered = sort_remote_plugins(
            &gallery.entries,
            filter_remote_plugins(&gallery.entries, &gallery.query, gallery.kind),
            gallery.sort,
        );
        let shown = gallery.visible.min(filtered.len());
        let remaining = filtered.len().saturating_sub(shown);
        let filtering = !gallery.query.trim().is_empty() || gallery.kind.is_some();
        let cards: Vec<AnyElement> = filtered
            .iter()
            .take(gallery.visible)
            .map(|&index| self.remote_plugin_card(index, &gallery.entries[index], cx))
            .collect();
        let body: AnyElement = if !cards.is_empty() {
            v_flex()
                .gap(px(8.))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .items_start()
                        .children(cards),
                )
                .when(remaining > 0, |el| {
                    el.child(
                        Button::new("remote-plugins-more")
                            .secondary()
                            .compact()
                            .label(format!("더 보기 ({remaining}개 남음)"))
                            .tooltip("다음 원격 플러그인 카드 묶음을 표시합니다")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.remote_plugins.visible += REMOTE_PAGE_SIZE;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element()
        } else if total > 0 && gallery.loaded && gallery.error.is_none() && filtering {
            div()
                .text_size(px(11.))
                .text_color(c(p.muted))
                .child(format!(
                    "검색·필터와 일치하는 원격 플러그인이 없습니다 (전체 {total}개)."
                ))
                .into_any_element()
        } else {
            div()
                .text_size(px(11.))
                .text_color(c(p.muted))
                .child(if gallery.loaded && gallery.error.is_none() {
                    "원격 인덱스에 등록된 플러그인이 없습니다."
                } else {
                    "‘원격 새로고침’을 누르면 인덱스를 받아오고, 성공한 인덱스는 캐시되어 오프라인에서도 표시됩니다."
                })
                .into_any_element()
        };
        // Search box + kind chips + shown counts (paging resets to one page
        // whenever the query or chip changes).
        let chip = |label: &str, active: bool, target: Option<&'static str>| -> AnyElement {
            div()
                .id(SharedString::from(format!(
                    "remote-plugin-kind-{}",
                    target.unwrap_or("all")
                )))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(999.))
                .cursor_pointer()
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .when(active, |el| el.bg(c(p.accent)).text_color(c(p.cover_bg)))
                .when(!active, |el| {
                    el.bg(c(p.control))
                        .text_color(c(p.muted))
                        .hover(|style| style.text_color(c(p.text)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.remote_plugins.kind = target;
                    this.remote_plugins.visible = REMOTE_PAGE_SIZE;
                    cx.notify();
                }))
                .child(label.to_string())
                .into_any_element()
        };
        let filter_row = h_flex()
            .gap(px(5.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .w(px(180.))
                    .flex_none()
                    .rounded(px(8.))
                    .bg(c(p.cover_bg))
                    .border_1()
                    .border_color(if filtering {
                        c(p.accent)
                    } else {
                        c(p.border_soft)
                    })
                    .child(Input::new(&self.remote_plugin_filter).cleanable(true)),
            )
            .child(chip("전체", gallery.kind.is_none(), None))
            .child(chip("DSP", gallery.kind == Some("dsp"), Some("dsp")))
            .child(chip(
                "VIS",
                gallery.kind == Some("visualizer"),
                Some("visualizer"),
            ))
            .child(chip(
                "ACTION",
                gallery.kind == Some("action"),
                Some("action"),
            ))
            .child(chip("VU", gallery.kind == Some("vumeter"), Some("vumeter")))
            .child(
                div()
                    .id("remote-plugins-sort")
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(if gallery.sort == RemoteSort::Default {
                        c(p.border_soft)
                    } else {
                        c(p.accent)
                    })
                    .cursor_pointer()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if gallery.sort == RemoteSort::Default {
                        c(p.muted)
                    } else {
                        c(p.accent)
                    })
                    .hover(|style| style.text_color(c(p.text)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.remote_plugins.sort = this.remote_plugins.sort.next();
                        this.remote_plugins.visible = REMOTE_PAGE_SIZE;
                        cx.notify();
                    }))
                    .child(format!("정렬: {}", gallery.sort.label())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child(if filtering {
                        format!("{shown} / {}개 표시 · 전체 {total}개", filtered.len())
                    } else if total > shown {
                        format!("{total}개 중 {shown}개 표시")
                    } else {
                        format!("{total}개")
                    }),
            );
        let status_line: AnyElement = if let Some(error) = gallery.error.as_ref() {
            h_flex()
                .gap(px(6.))
                .items_start()
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(13.))
                        .text_color(c(p.accent_alt)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(10.5))
                        .text_color(c(p.accent_alt))
                        .child(error.clone()),
                )
                .into_any_element()
        } else if let Some(status) = gallery.status.as_ref() {
            div()
                .text_size(px(10.5))
                .text_color(c(p.muted))
                .child(status.clone())
                .into_any_element()
        } else {
            div()
                .text_size(px(10.5))
                .text_color(c(p.dim))
                .child(format!(
                    "인덱스 URL: {} · 다른 서버를 쓰려면 {} 환경 변수를 설정하세요",
                    gallery.index_url,
                    remote_plugins::PLUGIN_INDEX_ENV
                ))
                .into_any_element()
        };
        v_flex()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Store)
                            .size(px(15.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child("원격 플러그인 마켓"),
                    )
                    .when(gallery.from_cache, |el| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(999.))
                                .bg(c(p.accent_alt))
                                .text_size(px(9.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(p.bg))
                                .child("캐시"),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(gallery.index_url.clone()),
                    )
                    .child(
                        Button::new("remote-plugins-refresh")
                            .secondary()
                            .compact()
                            .icon(IconName::RefreshCw)
                            .loading(gallery.loading)
                            .label(if gallery.loading {
                                "불러오는 중…"
                            } else {
                                "원격 새로고침"
                            })
                            .tooltip(format!(
                                "{} (또는 기본 GitHub Pages 주소)에서 index.json을 받아 플러그인 목록을 갱신합니다",
                                remote_plugins::PLUGIN_INDEX_ENV
                            ))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.refresh_remote_plugins(cx);
                            })),
                    )
                    .when(gallery.loading, |el| {
                        el.child(
                            Button::new("remote-plugins-cancel")
                                .secondary()
                                .compact()
                                .label("취소")
                                .tooltip("진행 중인 원격 플러그인 인덱스 요청을 취소합니다")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.cancel_refresh_remote_plugins(cx);
                                })),
                        )
                    }),
            )
            .child(status_line)
            .child(filter_row)
            .child(body)
            .into_any_element()
    }

    fn remote_plugin_card(
        &self,
        index: usize,
        entry: &RemotePluginEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *self.palette();
        let installed_version = self
            .state
            .plugins
            .iter()
            .find(|plugin| !plugin.built_in && plugin.id == entry.id)
            .map(|plugin| plugin.version.clone());
        let installing = self.remote_plugins.installing.as_deref() == Some(entry.id.as_str());
        let id_install = entry.id.clone();
        let id_remove = entry.id.clone();
        let (action_label, action_primary) = match installed_version.as_deref() {
            Some(version)
                if updater::compare_versions(&entry.version, version)
                    == std::cmp::Ordering::Greater =>
            {
                ("업데이트", true)
            }
            Some(_) => ("재설치", false),
            None => ("설치", true),
        };
        let meta = if entry.author.is_empty() {
            format!("v{} · {}", entry.version, entry.id)
        } else {
            format!("v{} · {} · {}", entry.version, entry.id, entry.author)
        };
        let permission_chips: Vec<AnyElement> = if entry.permissions.is_empty() {
            vec![
                div()
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child("권한 없음")
                    .into_any_element(),
            ]
        } else {
            entry
                .permissions
                .iter()
                .map(|token| {
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(c(p.control))
                        .text_size(px(9.))
                        .text_color(c(p.muted))
                        .child(plugin_permission_label(token))
                        .into_any_element()
                })
                .collect()
        };
        v_flex()
            .w(px(268.))
            .flex_none()
            .gap(px(4.))
            .p(px(10.))
            .rounded(px(10.))
            .bg(c(p.panel_alt))
            .border_1()
            .border_color(if installed_version.is_some() {
                c(p.accent)
            } else {
                c(p.border_soft)
            })
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(c(p.control))
                            .font(palette_mono_font(&p))
                            .text_size(px(8.5))
                            .text_color(c(p.accent_alt))
                            .child(plugin_kind_badge(&entry.kind)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(entry.name.clone()),
                    )
                    .when(installed_version.is_some(), |el| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(999.))
                                .bg(c(p.accent))
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(p.bg))
                                .child("설치됨"),
                        )
                    }),
            )
            .child(
                div()
                    .truncate()
                    .font(palette_mono_font(&p))
                    .text_size(px(9.5))
                    .text_color(c(p.dim))
                    .child(meta),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(c(p.muted))
                    .child(if entry.about.is_empty() {
                        entry.name.clone()
                    } else {
                        entry.about.clone()
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child("권한"),
                    )
                    .children(permission_chips)
                    .when(!entry.signature.is_empty(), |el| {
                        el.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(c(p.accent).opacity(0.18))
                                .text_size(px(9.))
                                .text_color(c(p.accent))
                                .child("서명 있음"),
                        )
                    })
                    .when(!entry.publisher.is_empty(), |el| {
                        el.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(c(p.accent_alt).opacity(0.16))
                                .text_size(px(9.))
                                .text_color(c(p.accent_alt))
                                .child(format!("게시자 {}", entry.publisher)),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap(px(5.))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .font(palette_mono_font(&p))
                            .text_size(px(9.))
                            .text_color(c(p.dim))
                            .child(entry.file.clone()),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .when(installed_version.is_some(), |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "remote-plugin-remove-{index}"
                                    )))
                                    .compact()
                                    .secondary()
                                    .label("제거")
                                    .tooltip(
                                        "설치된 사용자 플러그인 폴더와 관련 설정을 삭제합니다",
                                    )
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.remove_user_plugin(&id_remove, cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!(
                                    "remote-plugin-install-{index}"
                                )))
                                .compact()
                                .loading(installing)
                                .when(action_primary, |button| button.primary())
                                .when(!action_primary, |button| button.secondary())
                                .label(if installing { "받는 중…" } else { action_label })
                                .tooltip(
                                    "플러그인 ZIP을 받아 SHA-256·경로·manifest·id 일치를 검증한 뒤 <config>/plugins/<id>/에 설치합니다",
                                )
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _window, cx| {
                                        this.install_remote_plugin(&id_install, cx);
                                    },
                                )),
                            )
                            .when(installing, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "remote-plugin-cancel-{index}"
                                    )))
                                    .compact()
                                    .secondary()
                                    .label("취소")
                                    .tooltip(
                                        "진행 중인 플러그인 다운로드를 취소합니다 (아무것도 설치되지 않습니다)",
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _window, cx| {
                                            this.cancel_install_remote_plugin(cx);
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn plugin_card(
        &self,
        plugin: PluginInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let p = *self.palette();
        let kind_label: &'static str = match plugin.kind.as_str() {
            "dsp" => "DSP",
            "visualizer" => "VIS",
            "action" => "ACTION",
            "vumeter" => "VU",
            _ => "PLUGIN",
        };
        let kind_color = match plugin.kind.as_str() {
            "dsp" => p.accent,
            "visualizer" => p.accent_alt,
            "action" => p.text,
            _ => p.muted,
        };
        let enabled = plugin.enabled;
        let id = plugin.id.clone();
        let toggle_id = SharedString::from(format!("plugin-toggle-{}", plugin.id));
        let delete_id = plugin.id.clone();
        let delete_armed = self.plugin_confirm_delete.as_deref() == Some(plugin.id.as_str());
        let params = if plugin.params.is_empty() {
            String::new()
        } else {
            format!(" · 파라미터 {}개", plugin.params.len())
        };
        let description = plugin
            .description
            .clone()
            .unwrap_or_else(|| "설명 없음".to_string());
        let author = plugin
            .author
            .clone()
            .unwrap_or_else(|| "momsory".to_string());
        let param_rows: Vec<AnyElement> = if plugin.params.is_empty() {
            Vec::new()
        } else if enabled {
            plugin
                .params
                .iter()
                .map(|param| {
                    let pid_dec = plugin.id.clone();
                    let pid_inc = plugin.id.clone();
                    let pid_reset = plugin.id.clone();
                    let id_dec = param.id.clone();
                    let id_inc = param.id.clone();
                    let id_reset = param.id.clone();
                    h_flex()
                        .w_full()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .w(px(112.))
                                .flex_none()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(c(p.text))
                                .child(param.name.clone()),
                        )
                        .child(self.editor_action_button(
                            format!("plugin-param-{}-{}-dec", plugin.id, param.id),
                            "−",
                            false,
                            cx,
                            move |this, cx| this.adjust_plugin_param(&pid_dec, &id_dec, -1.0, cx),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_align(gpui_kit::TextAlign::Center)
                                .font(palette_mono_font(&p))
                                .text_size(px(10.5))
                                .text_color(c(p.accent))
                                .child(format_param_value(param.value, param.unit.as_deref())),
                        )
                        .child(self.editor_action_button(
                            format!("plugin-param-{}-{}-inc", plugin.id, param.id),
                            "+",
                            false,
                            cx,
                            move |this, cx| this.adjust_plugin_param(&pid_inc, &id_inc, 1.0, cx),
                        ))
                        .child(self.editor_action_button(
                            format!("plugin-param-{}-{}-reset", plugin.id, param.id),
                            "↺",
                            false,
                            cx,
                            move |this, cx| this.reset_plugin_param(&pid_reset, &id_reset, cx),
                        ))
                        .child(
                            div()
                                .w(px(92.))
                                .flex_none()
                                .text_align(gpui_kit::TextAlign::Right)
                                .font(palette_mono_font(&p))
                                .text_size(px(9.))
                                .text_color(c(p.dim))
                                .child(format!(
                                    "{} – {}",
                                    format_param_value(param.min, None),
                                    format_param_value(param.max, param.unit.as_deref())
                                )),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            vec![
                div()
                    .text_size(px(10.5))
                    .text_color(c(p.dim))
                    .child("사용을 켜면 파라미터를 조절할 수 있습니다.")
                    .into_any_element(),
            ]
        };
        v_flex()
            .w_full()
            .gap(px(10.))
            .p(px(14.))
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(if enabled { c(p.accent) } else { c(p.border) })
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .w(px(46.))
                            .h(px(46.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(11.))
                            .bg(c(p.panel_alt))
                            .border_1()
                            .border_color(c(p.border_soft))
                            .font(palette_mono_font(&p))
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(kind_color))
                            .child(kind_label),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .gap(px(7.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(p.text))
                                            .child(plugin.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .font(palette_mono_font(&p))
                                            .text_size(px(9.5))
                                            .text_color(c(p.dim))
                                            .child(format!("v{}", plugin.version)),
                                    )
                                    .when(plugin.built_in, |el| {
                                        el.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(5.))
                                                .bg(c(p.panel_alt))
                                                .text_size(px(9.))
                                                .text_color(c(p.muted))
                                                .child("built-in"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(p.muted))
                                    .child(description),
                            )
                            .child(
                                div()
                                    .font(palette_mono_font(&p))
                                    .text_size(px(9.5))
                                    .text_color(c(p.dim))
                                    .child(format!("{}{} · {}", author, params, plugin.id)),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(4.))
                            .items_center()
                            .when(!plugin.built_in, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "plugin-delete-{}",
                                        plugin.id
                                    )))
                                    .compact()
                                    .secondary()
                                    .label(if delete_armed { "삭제 확인" } else { "삭제" })
                                    .tooltip(
                                        "사용자 플러그인 폴더와 관련 설정을 삭제합니다 (한 번 더 클릭하면 삭제)",
                                    )
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.confirm_remove_user_plugin(&delete_id, cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                Button::new(toggle_id)
                                    .when(enabled, |button| button.primary())
                                    .when(!enabled, |button| button.secondary())
                                    .icon(if enabled {
                                        IconName::Check
                                    } else {
                                        IconName::Plus
                                    })
                                    .label(if enabled { "사용 중" } else { "사용" })
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.toggle_plugin(&id, !enabled, cx);
                                        },
                                    )),
                            ),
                    ),
            )
            .when(!param_rows.is_empty(), |el| {
                el.child(
                    v_flex()
                        .w_full()
                        .gap(px(5.))
                        .pl(px(58.))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("파라미터"),
                        )
                        .children(param_rows),
                )
            })
    }
}

/// Compact mock preview for a remote theme card built from the index's
/// optional `preview` colors (missing/invalid colors fall back to the active
/// palette). Shown before the theme is downloaded, so users can judge a
/// remote theme without installing it.
fn remote_theme_preview(preview: &RemoteThemePreview, p: &Palette) -> AnyElement {
    let bg = parse_css_color(&preview.bg).unwrap_or(c(p.panel));
    let panel = parse_css_color(&preview.panel).unwrap_or(bg);
    let text = parse_css_color(&preview.text).unwrap_or(c(p.text));
    let accent = parse_css_color(&preview.accent).unwrap_or(c(p.accent));
    let accent_alt = parse_css_color(&preview.accent_alt).unwrap_or(accent);
    v_flex()
        .w_full()
        .h(px(66.))
        .flex_none()
        .rounded(px(8.))
        .bg(bg)
        .p(px(7.))
        .gap(px(6.))
        .overflow_hidden()
        .child(
            h_flex()
                .gap(px(5.))
                .items_center()
                .flex_none()
                .child(div().w(px(42.)).h(px(6.)).rounded_full().bg(accent))
                .child(
                    div()
                        .w(px(56.))
                        .h(px(5.))
                        .rounded_full()
                        .bg(text)
                        .opacity(0.9),
                )
                .child(
                    div()
                        .w(px(26.))
                        .h(px(5.))
                        .rounded_full()
                        .bg(text)
                        .opacity(0.45),
                ),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(6.))
                .items_stretch()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(4.))
                        .p(px(6.))
                        .rounded(px(6.))
                        .bg(panel)
                        .child(
                            div()
                                .w(px(58.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(text)
                                .opacity(0.85),
                        )
                        .child(div().w(px(38.)).h(px(4.)).rounded_full().bg(accent_alt)),
                )
                .child(
                    h_flex()
                        .w(px(46.))
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .bg(panel)
                        .child(div().size(px(14.)).rounded_full().bg(accent)),
                ),
        )
        .into_any_element()
}

fn theme_preview(p: &Palette) -> impl IntoElement + 'static {
    div()
        .relative()
        .w_full()
        .h(px(132.))
        .bg(c(p.bg))
        .overflow_hidden()
        .child(
            v_flex()
                .absolute()
                .left(px(10.))
                .top(px(10.))
                .bottom(px(10.))
                .w(px(64.))
                .p(px(7.))
                .gap(px(5.))
                .rounded(px(8.))
                .bg(c(p.panel))
                .border_1()
                .border_color(c(p.border))
                .child(div().w(px(30.)).h(px(5.)).rounded_full().bg(c(p.accent)))
                .child(div().w(px(40.)).h(px(4.)).rounded_full().bg(c(p.muted)))
                .child(div().w(px(26.)).h(px(4.)).rounded_full().bg(c(p.dim)))
                .child(div().w(px(36.)).h(px(4.)).rounded_full().bg(c(p.dim))),
        )
        .child(
            h_flex()
                .absolute()
                .right(px(10.))
                .top(px(10.))
                .w(px(212.))
                .h(px(70.))
                .p(px(9.))
                .gap(px(9.))
                .rounded(px(8.))
                .bg(c(p.panel))
                .border_1()
                .border_color(c(p.border))
                .child(
                    div()
                        .size(px(46.))
                        .flex_none()
                        .rounded(px(7.))
                        .bg(c(p.cover_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(16.)).rounded_full().bg(c(p.accent))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(5.))
                        .child(div().w(px(104.)).h(px(7.)).rounded_full().bg(c(p.text)))
                        .child(div().w(px(66.)).h(px(5.)).rounded_full().bg(c(p.muted)))
                        .child(
                            h_flex()
                                .gap(px(3.))
                                .items_end()
                                .child(div().w(px(44.)).h(px(4.)).rounded_full().bg(c(p.accent)))
                                .child(
                                    div().w(px(8.)).h(px(4.)).rounded_full().bg(c(p.accent_alt)),
                                ),
                        ),
                ),
        )
        .child(
            h_flex()
                .absolute()
                .right(px(10.))
                .bottom(px(10.))
                .w(px(212.))
                .h(px(30.))
                .px(px(9.))
                .gap(px(6.))
                .items_center()
                .rounded(px(8.))
                .bg(c(p.panel_alt))
                .border_1()
                .border_color(c(p.border_soft))
                .child(div().size(px(14.)).rounded_full().bg(c(p.accent)))
                .child(div().w(px(100.)).h(px(4.)).rounded_full().bg(c(p.muted)))
                .child(div().w(px(28.)).h(px(4.)).rounded_full().bg(c(p.dim))),
        )
}

fn load_cover_image(path: &str) -> Option<Arc<Image>> {
    if path.is_empty() {
        return None;
    }
    read_cover_thumb_bytes(path, 512).ok().and_then(|bytes| {
        image_format_for(&bytes).map(|format| Arc::new(Image::from_bytes(format, bytes)))
    })
}

fn leaf_name(path: &str) -> String {
    path.split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .last()
        .unwrap_or(path)
        .to_string()
}

/// Folder groups of a playlist queue in queue order (`(folder_key, label,
/// [(queue_index, track)])`), keeping only entries whose index passes
/// `include` and dropping groups without included tracks. A `.` folder label
/// is shown as the leaf name of the folder key. Used for the normal playlist
/// views (`include` accepts everything) and for search results (the match
/// indices), so both keep the same groups and order.
fn group_queue_tracks(
    queue: &[Track],
    include: impl Fn(usize) -> bool,
) -> Vec<(String, String, Vec<(usize, Track)>)> {
    let mut groups: Vec<(String, String, Vec<(usize, Track)>)> = Vec::new();
    for (index, track) in queue.iter().enumerate() {
        if !include(index) {
            continue;
        }
        let label = if track.folder_label == "." {
            leaf_name(&track.folder_key)
        } else {
            track.folder_label.clone()
        };
        match groups
            .iter_mut()
            .find(|(key, _, _)| *key == track.folder_key)
        {
            Some((_, _, items)) => items.push((index, track.clone())),
            None => groups.push((
                track.folder_key.clone(),
                label,
                vec![(index, track.clone())],
            )),
        }
    }
    groups
}

/// Queue indices shown by the playlist views: all tracks, the advanced-search
/// matches when a query is active (`search_queue`), optionally restricted to
/// tracks with a custom background color (`onlyColored`). The two filters
/// combine as AND; the result stays in queue order without duplicates.
fn queue_visible_indices(
    len: usize,
    query_matches: Option<&[usize]>,
    only_colored: bool,
    is_colored: impl Fn(usize) -> bool,
) -> Vec<usize> {
    let mut indices: Vec<usize> = match query_matches {
        Some(matches) => matches
            .iter()
            .copied()
            .filter(|index| *index < len)
            .collect(),
        None => (0..len).collect(),
    };
    indices.sort_unstable();
    indices.dedup();
    if only_colored {
        indices.retain(|index| is_colored(*index));
    }
    indices
}

/// Empty-state title + hint for the filtered playlist, matching the web
/// `Playlist.svelte` texts for the colored-only filter alone, colored-only
/// combined with a search query, and a search query with no matches.
fn queue_empty_message(query: &str, only_colored: bool) -> (String, Option<&'static str>) {
    let query = query.trim();
    if only_colored && query.is_empty() {
        (
            "색을 지정한 곡이 없습니다.".to_string(),
            Some("곡을 우클릭해 색을 지정하면 여기에만 표시됩니다."),
        )
    } else if only_colored {
        (
            format!("“{query}” 검색 결과 중 색을 지정한 곡이 없습니다."),
            Some("색 지정 보기를 끄면 검색 결과가 모두 표시됩니다."),
        )
    } else {
        (
            format!("“{query}” 검색 결과가 없습니다."),
            Some(
                "필드 검색: title: artist: album: file: path: folder: ext: · 제외: -단어 · 문구: \"여러 단어\"",
            ),
        )
    }
}

/// Case-insensitive AND search over a pre-built haystack: every
/// whitespace-separated term of `query` must appear in `haystack` (an empty
/// query matches everything).
fn remote_query_matches(haystack: &str, query: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|term| haystack.contains(&term.to_lowercase()))
}

/// Indices of remote theme entries matching `query` (id, name, author, tags,
/// about) and the optional mode chip (`dark` / `light` / `system`), in index
/// order. Used by the remote theme gallery's search box, mode chips and
/// "더 보기" paging.
fn filter_remote_themes(
    entries: &[RemoteThemeEntry],
    query: &str,
    mode: Option<&str>,
) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| mode.is_none_or(|mode| entry.mode.eq_ignore_ascii_case(mode)))
        .filter(|(_, entry)| {
            let haystack = format!(
                "{} {} {} {} {}",
                entry.id,
                entry.name,
                entry.author,
                entry.tags.join(" "),
                entry.about
            );
            remote_query_matches(&haystack, query)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Indices of remote plugin entries matching `query` (id, name, author,
/// kind, about, permissions) and the optional kind chip (`dsp` /
/// `visualizer` / `action` / `vumeter`), in index order. Used by the remote
/// plugin market's search box, kind chips and "더 보기" paging.
fn filter_remote_plugins(
    entries: &[RemotePluginEntry],
    query: &str,
    kind: Option<&str>,
) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| kind.is_none_or(|kind| entry.kind.eq_ignore_ascii_case(kind)))
        .filter(|(_, entry)| {
            let haystack = format!(
                "{} {} {} {} {} {}",
                entry.id,
                entry.name,
                entry.author,
                entry.kind,
                entry.about,
                entry.permissions.join(" ")
            );
            remote_query_matches(&haystack, query)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Client-side sort order for the remote theme/plugin cards (the index has
/// no server-side query API). `Default` keeps the index order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RemoteSort {
    #[default]
    Default,
    Name,
    Author,
}

impl RemoteSort {
    fn label(self) -> &'static str {
        match self {
            RemoteSort::Default => "기본",
            RemoteSort::Name => "이름",
            RemoteSort::Author => "작성자",
        }
    }

    fn next(self) -> Self {
        match self {
            RemoteSort::Default => RemoteSort::Name,
            RemoteSort::Name => RemoteSort::Author,
            RemoteSort::Author => RemoteSort::Default,
        }
    }
}

fn cmp_remote_text(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase().cmp(&right.to_lowercase())
}

/// Sorts the filtered remote theme indices (`Default` keeps index order; `Name`
/// / `Author` compare case-insensitively and break ties by id). Paging and
/// filtering still index into the original `entries` slice.
fn sort_remote_themes(
    entries: &[RemoteThemeEntry],
    indices: Vec<usize>,
    sort: RemoteSort,
) -> Vec<usize> {
    let mut sorted = indices;
    match sort {
        RemoteSort::Default => {}
        RemoteSort::Name => sorted.sort_by(|&left, &right| {
            let (a, b) = (&entries[left], &entries[right]);
            cmp_remote_text(&a.name, &b.name).then_with(|| cmp_remote_text(&a.id, &b.id))
        }),
        RemoteSort::Author => sorted.sort_by(|&left, &right| {
            let (a, b) = (&entries[left], &entries[right]);
            cmp_remote_text(&a.author, &b.author)
                .then_with(|| cmp_remote_text(&a.name, &b.name))
                .then_with(|| cmp_remote_text(&a.id, &b.id))
        }),
    }
    sorted
}

/// Sorts the filtered remote plugin indices; see [`sort_remote_themes`].
fn sort_remote_plugins(
    entries: &[RemotePluginEntry],
    indices: Vec<usize>,
    sort: RemoteSort,
) -> Vec<usize> {
    let mut sorted = indices;
    match sort {
        RemoteSort::Default => {}
        RemoteSort::Name => sorted.sort_by(|&left, &right| {
            let (a, b) = (&entries[left], &entries[right]);
            cmp_remote_text(&a.name, &b.name).then_with(|| cmp_remote_text(&a.id, &b.id))
        }),
        RemoteSort::Author => sorted.sort_by(|&left, &right| {
            let (a, b) = (&entries[left], &entries[right]);
            cmp_remote_text(&a.author, &b.author)
                .then_with(|| cmp_remote_text(&a.name, &b.name))
                .then_with(|| cmp_remote_text(&a.id, &b.id))
        }),
    }
    sorted
}

fn slider_value(value: SliderValue) -> f32 {
    match value {
        SliderValue::Single(value) => value,
        SliderValue::Range(start, _) => start,
    }
}

fn unique_skin_copy_id(base: &str, existing: &[String]) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "custom-skin" } else { base };
    let candidate = format!("{base}-copy");
    if !existing.iter().any(|id| id == &candidate) {
        return candidate;
    }
    for index in 2..1000 {
        let candidate = format!("{base}-copy-{index}");
        if !existing.iter().any(|id| id == &candidate) {
            return candidate;
        }
    }
    format!("{base}-copy-{}", existing.len() + 1)
}

fn unique_skin_copy_name(base: &str, existing: &[String]) -> String {
    let base = base.trim();
    let candidate = format!("{base} 복사본");
    if !existing.iter().any(|name| name == &candidate) {
        return candidate;
    }
    for index in 2..1000 {
        let candidate = format!("{base} 복사본 {index}");
        if !existing.iter().any(|name| name == &candidate) {
            return candidate;
        }
    }
    format!("{base} 복사본 {}", existing.len() + 1)
}

/// Bundle id + copy flag for loading skin `id` into the editor: `default`
/// loads the hidden `modern` template as an editable copy, embedded built-ins
/// load as copies, user skins load in place. `skins` is `(id, built_in)`.
fn editor_skin_target(id: &str, skins: &[(String, bool)]) -> (String, bool) {
    if id == "default" {
        return ("modern".to_string(), true);
    }
    let built_in = skins
        .iter()
        .any(|(skin_id, built_in)| skin_id == id && *built_in);
    (id.to_string(), built_in)
}

/// Index shown by the editor's `스킨 불러오기` cycle row for the current draft:
/// the matching listed skin, otherwise the Modern template entry for
/// `modern*` copies (e.g. `modern-copy`), otherwise the first skin.
fn editor_skin_cycle_index(draft_id: &str, skins: &[(String, bool)]) -> usize {
    if let Some(index) = skins.iter().position(|(id, _)| id == draft_id) {
        return index;
    }
    // Editable copies are named `<base>-copy` / `<base>-copy-N`: highlight the
    // source skin they were created from.
    let base = draft_id
        .rsplit_once("-copy")
        .map(|(head, tail)| {
            let numbered = tail.strip_prefix('-').is_some_and(|digits| {
                !digits.is_empty() && digits.chars().all(|digit| digit.is_ascii_digit())
            });
            if tail.is_empty() || numbered {
                head
            } else {
                draft_id
            }
        })
        .unwrap_or(draft_id);
    if let Some(index) = skins.iter().position(|(id, _)| id == base) {
        return index;
    }
    if base.starts_with("modern") || draft_id.starts_with("modern") {
        if let Some(index) = skins.iter().position(|(id, _)| id == "default") {
            return index;
        }
    }
    0
}

fn cycle_name<'a>(
    names: &[&'a str],
    current: Option<&str>,
    direction: i32,
    fallback: Option<&'a str>,
) -> Option<&'a str> {
    if names.is_empty() {
        return fallback;
    }
    let forward = direction >= 0;
    let index = current.and_then(|current| names.iter().position(|name| *name == current));
    match index {
        Some(index) => {
            let len = names.len();
            let next = if forward {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            };
            Some(names[next])
        }
        None => Some(if forward {
            names[0]
        } else {
            names[names.len() - 1]
        }),
    }
}

fn find_element<'a>(elements: &'a [Element], id: &str) -> Option<&'a Element> {
    for element in elements {
        if element.id() == id {
            return Some(element);
        }
        if let Some(found) = element
            .children()
            .and_then(|children| find_element(children, id))
        {
            return Some(found);
        }
    }
    None
}

fn find_element_mut<'a>(elements: &'a mut [Element], id: &str) -> Option<&'a mut Element> {
    let index = elements.iter().position(|element| {
        element.id() == id
            || element
                .children()
                .is_some_and(|children| find_element(children, id).is_some())
    })?;
    if elements[index].id() == id {
        return Some(&mut elements[index]);
    }
    let children = elements[index].children_mut()?;
    find_element_mut(children, id)
}

fn element_type_name(element: &Element) -> &'static str {
    match element {
        Element::Image(_) => "Image",
        Element::Text(_) => "Text",
        Element::Button(_) => "Button",
        Element::Slider(_) => "Slider",
        Element::SeekBar(_) => "SeekBar",
        Element::Knob(_) => "Knob",
        Element::CoverArt(_) => "CoverArt",
        Element::Spectrum(_) => "Spectrum",
        Element::VuMeter(_) => "VuMeter",
        Element::Animator(_) => "Animator",
        Element::Container(_) => "Container",
    }
}

/// Reduces a selected-id set to top-level selections: elements nested inside
/// another selected container are dropped (the container already carries
/// them). Order follows the layer tree.
fn selected_root_ids(elements: &[Element], selected: &BTreeSet<String>) -> Vec<String> {
    fn walk(
        elements: &[Element],
        selected: &BTreeSet<String>,
        under_selected: bool,
        out: &mut Vec<String>,
    ) {
        for element in elements {
            let is_selected = selected.contains(element.id());
            if is_selected && !under_selected {
                out.push(element.id().to_string());
            }
            if let Element::Container(container) = element {
                walk(
                    &container.children,
                    selected,
                    under_selected || is_selected,
                    out,
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(elements, selected, false, &mut out);
    out
}

/// Ids of every ancestor container of `target` (outermost → innermost).
fn element_ancestor_ids(elements: &[Element], target: &str) -> Vec<String> {
    fn find(elements: &[Element], target: &str, path: &mut Vec<String>) -> bool {
        for element in elements {
            if element.id() == target {
                return true;
            }
            if let Element::Container(container) = element {
                path.push(element.id().to_string());
                if find(&container.children, target, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = Vec::new();
    if find(elements, target, &mut path) {
        path
    } else {
        Vec::new()
    }
}

fn flatten_editor_elements(elements: &[Element]) -> Vec<(usize, &'static str, String)> {
    fn walk(elements: &[Element], depth: usize, out: &mut Vec<(usize, &'static str, String)>) {
        for element in elements {
            out.push((depth, element_type_name(element), element.id().to_string()));
            if let Some(children) = element.children() {
                walk(children, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(elements, 0, &mut out);
    out
}

fn absolute_rect_for(elements: &[Element], id: &str) -> Option<[f32; 4]> {
    fn walk(elements: &[Element], id: &str, offset: [f32; 2]) -> Option<[f32; 4]> {
        for element in elements {
            let rect = element.rect();
            let absolute = [rect[0] + offset[0], rect[1] + offset[1], rect[2], rect[3]];
            if element.id() == id {
                return Some(absolute);
            }
            if let Some(found) = element
                .children()
                .and_then(|children| walk(children, id, [absolute[0], absolute[1]]))
            {
                return Some(found);
            }
        }
        None
    }
    walk(elements, id, [0.0, 0.0])
}

fn eval_number_binding(
    binding: &str,
    state: &PlayerState,
    position_ms: u64,
    duration_ms: u64,
) -> f32 {
    match binding {
        "player.positionMs" => position_ms as f32,
        "player.durationMs" => duration_ms as f32,
        "player.volume" => state.volume,
        "player.queueLength" => state.queue.len() as f32,
        _ => 0.0,
    }
}

/// Whether `elements` contain any `Animator` strip (recursing into containers).
#[allow(dead_code)]
fn contains_animator(elements: &[Element]) -> bool {
    elements.iter().any(|element| {
        matches!(element, Element::Animator(_)) || element.children().is_some_and(contains_animator)
    })
}

fn viewbox_paths(bounds: Bounds<Pixels>, shapes: &[(Vec<(f32, f32)>, Hsla)]) -> Vec<(Path, Hsla)> {
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    let unit = width.min(height) / 100.0;
    let offset_x = bounds.origin.x.as_f32() + (width - 100.0 * unit) / 2.0;
    let offset_y = bounds.origin.y.as_f32() + (height - 100.0 * unit) / 2.0;
    shapes
        .iter()
        .filter_map(|(points, color)| {
            if points.len() < 3 {
                return None;
            }
            let pixels: Vec<Point<Pixels>> = points
                .iter()
                .map(|(x, y)| point(px(offset_x + x * unit), px(offset_y + y * unit)))
                .collect();
            let mut builder = PathBuilder::fill();
            builder.add_polygon(&pixels, true);
            builder.build().ok().map(|path| (path, *color))
        })
        .collect()
}

/// User plugin folder (`<config>/plugins`) derived from `<config>/themes`.
fn plugins_dir_for(themes_dir: &std::path::Path) -> PathBuf {
    themes_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.join("plugins"))
        .unwrap_or_else(|| themes_dir.join("plugins"))
}

/// Human-readable plugin kind badge label.
fn plugin_kind_badge(kind: &str) -> &'static str {
    match kind {
        "dsp" => "DSP · WASM",
        "visualizer" => "VIS · JS",
        "action" => "ACTION",
        "vumeter" => "VU",
        _ => "PLUGIN",
    }
}

/// Human-readable permission label with the raw token in parentheses for
/// unknown tokens (shown in the remote plugin card chips).
fn plugin_permission_label(token: &str) -> String {
    match token {
        "spectrum" => "스펙트럼".to_string(),
        "storage" => "로컬 저장소".to_string(),
        "playback" => "재생 제어".to_string(),
        "files" => "파일 접근".to_string(),
        "network" => "네트워크".to_string(),
        "audio" => "오디오 처리".to_string(),
        other => format!("{other}"),
    }
}

/// Human-readable byte size for the updater progress / verified lines.
fn format_update_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Tray hover tooltip for the current playback state, e.g.
/// `momsory — 재생 중: Title — Artist` (just `momsory` when nothing is loaded).
fn tray_tooltip_text(status: PlaybackStatus, title: &str, artist: &str) -> String {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() {
        return "momsory".to_string();
    }
    let status = match status {
        PlaybackStatus::Playing => "재생 중",
        PlaybackStatus::Paused => "일시정지",
        PlaybackStatus::Stopped => "정지",
    };
    if artist.is_empty() {
        format!("momsory — {status}: {title}")
    } else {
        format!("momsory — {status}: {title} — {artist}")
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> isize {
    match <Window as HasWindowHandle>::window_handle(window) {
        Ok(handle) => match handle.as_raw() {
            RawWindowHandle::Win32(win32) => win32.hwnd.get() as isize,
            _ => 0,
        },
        Err(_) => 0,
    }
}

#[cfg(not(windows))]
fn window_hwnd(_window: &Window) -> isize {
    0
}

/// Whether any (possibly nested) skin element is a `Spectrum` slot: the
/// analog VU meter replaces Spectrum slots, or VuMeter slots only when the
/// skin has no Spectrum (same rule as the web `SkinRenderer`).
fn skin_has_spectrum(elements: &[Element]) -> bool {
    elements.iter().any(|element| match element {
        Element::Spectrum(_) => true,
        Element::Container(container) => skin_has_spectrum(&container.children),
        _ => false,
    })
}

fn canvas_shapes(shapes: Vec<(Vec<(f32, f32)>, Hsla)>) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                move |bounds, _window, _cx| viewbox_paths(bounds, &shapes),
                |_bounds, paths, window, _cx| {
                    for (path, color) in paths {
                        window.paint_path(path, color);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

const EQ_FREQ_LABELS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
];

/// Same presets as `src/lib/eq-presets.ts` (10 bands, ±12 dB).
const EQ_PRESETS: [(&str, &str, [f32; 10]); 8] = [
    (
        "flat",
        "Flat",
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    ),
    (
        "rock",
        "Rock",
        [5.0, 4.0, 2.0, -1.0, -2.0, 0.0, 3.0, 5.0, 6.0, 5.0],
    ),
    (
        "pop",
        "Pop",
        [-1.0, 1.0, 3.0, 4.0, 3.0, 1.0, -1.0, -1.0, 0.0, 1.0],
    ),
    (
        "jazz",
        "Jazz",
        [3.0, 2.0, 1.0, 2.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
    ),
    (
        "classical",
        "Classical",
        [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
    ),
    (
        "bass",
        "Bass Boost",
        [8.0, 7.0, 5.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    ),
    (
        "vocal",
        "Vocal",
        [-2.0, -1.0, 0.0, 3.0, 5.0, 5.0, 4.0, 2.0, 0.0, -1.0],
    ),
    (
        "electronic",
        "Electronic",
        [5.0, 4.0, 1.0, -2.0, -1.0, 2.0, 4.0, 4.0, 5.0, 4.0],
    ),
];

fn format_param_value(value: f32, unit: Option<&str>) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let number = if (rounded - rounded.round()).abs() < 0.005 {
        format!("{rounded:.0}")
    } else {
        let text = format!("{rounded:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    match unit {
        Some(unit) if !unit.is_empty() => format!("{number} {unit}"),
        _ => number,
    }
}

fn format_appearance_size(size: f32) -> String {
    let rounded = (size * 2.0).round() / 2.0;
    if (rounded - rounded.round()).abs() < 0.01 {
        format!("{rounded:.0}px")
    } else {
        format!("{rounded:.1}px")
    }
}

fn format_gain(gain: f32) -> String {
    let rounded = (gain * 10.0).round() / 10.0;
    let base = if (rounded - rounded.round()).abs() < 0.01 {
        format!("{:.0}", rounded)
    } else {
        format!("{:.1}", rounded)
    };
    if rounded > 0.0 {
        format!("+{base}")
    } else {
        base
    }
}

fn eq_preset_for(gains: &[f32; 10]) -> Option<&'static str> {
    EQ_PRESETS
        .iter()
        .find(|(_, _, preset)| {
            preset
                .iter()
                .zip(gains.iter())
                .all(|(preset, gain)| (preset - gain).abs() < 0.26)
        })
        .map(|(id, _, _)| *id)
}

/// Reorders the library folder list when `folder_key` is dropped onto
/// `target_key`: dragging downwards lands after the target, dragging upwards
/// lands before it (the same rule as the playlist folder drag).
fn reorder_folder_order(
    order: &[String],
    folder_key: &str,
    target_key: &str,
) -> Option<Vec<String>> {
    if folder_key.eq_ignore_ascii_case(target_key) {
        return None;
    }
    let from = order
        .iter()
        .position(|key| key.eq_ignore_ascii_case(folder_key))?;
    let to = order
        .iter()
        .position(|key| key.eq_ignore_ascii_case(target_key))?;
    let mut next = order.to_vec();
    let moved = next.remove(from);
    let insert_at = to.min(next.len());
    next.insert(insert_at, moved);
    Some(next)
}

const EDITOR_ZOOM_STEPS: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

fn valid_element_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit())
        || last == b'-'
        || value.contains("--")
    {
        return false;
    }
    bytes
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn collect_element_ids(elements: &[Element], out: &mut Vec<String>) {
    for element in elements {
        out.push(element.id().to_string());
        if let Some(children) = element.children() {
            collect_element_ids(children, out);
        }
    }
}

fn set_element_id(element: &mut Element, id: String) {
    match element {
        Element::Image(item) => item.id = id,
        Element::Text(item) => item.id = id,
        Element::Button(item) => item.id = id,
        Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => item.id = id,
        Element::CoverArt(item) => item.id = id,
        Element::Spectrum(item) => item.id = id,
        Element::VuMeter(item) => item.id = id,
        Element::Animator(item) => item.id = id,
        Element::Container(item) => item.id = id,
    }
}

fn next_copy_id(used: &[String], base: &str) -> String {
    let mut head: String = base.chars().take(44).collect();
    while head.ends_with('-') {
        head.pop();
    }
    if head.is_empty() {
        head = "element".to_string();
    }
    let prefix = format!("{head}-copy");
    for index in 1..10_000 {
        let candidate = format!("{prefix}-{index}");
        if !used.iter().any(|id| id == &candidate) {
            return candidate;
        }
    }
    format!("{prefix}-{}", used.len() + 1)
}

fn refresh_subtree_ids(element: &mut Element, used: &mut Vec<String>) {
    let Some(children) = element.children_mut() else {
        return;
    };
    for child in children {
        let fresh = next_copy_id(used, child.id());
        used.push(fresh.clone());
        set_element_id(child, fresh);
        refresh_subtree_ids(child, used);
    }
}

/// Inserts `copy` right after the element with `id` (same parent / z slot).
/// Returns `Some(copy)` while the target has not been found yet.
fn insert_sibling_after(elements: &mut Vec<Element>, id: &str, copy: Element) -> Option<Element> {
    if let Some(index) = elements.iter().position(|element| element.id() == id) {
        elements.insert(index + 1, copy);
        return None;
    }
    let mut pending = Some(copy);
    for element in elements.iter_mut() {
        let Some(current) = pending.take() else {
            break;
        };
        if let Some(children) = element.children_mut() {
            pending = insert_sibling_after(children, id, current);
        } else {
            pending = Some(current);
        }
    }
    pending
}

fn parent_container_id(elements: &[Element], target: &str) -> Option<String> {
    for element in elements {
        if let Element::Container(container) = element {
            if container.children.iter().any(|child| child.id() == target) {
                return Some(container.id.clone());
            }
            if let Some(found) = parent_container_id(&container.children, target) {
                return Some(found);
            }
        }
    }
    None
}

/// Every element id in `element`'s subtree (including itself), used to exclude
/// an element and its descendants from container move targets.
fn collect_subtree_ids(element: &Element, out: &mut BTreeSet<String>) {
    out.insert(element.id().to_string());
    if let Some(children) = element.children() {
        for child in children {
            collect_subtree_ids(child, out);
        }
    }
}

/// Containers the selected element may be moved into as `(id, label)` pairs in
/// draw order (depth-first, `· ` indentation per depth), excluding the element
/// itself and its descendants. Mirrors the web SkinEditor `containerTargets()`;
/// the skin root is implicit.
fn container_targets(elements: &[Element], selected_id: &str) -> Vec<(String, String)> {
    let Some(selected) = find_element(elements, selected_id) else {
        return Vec::new();
    };
    let mut excluded = BTreeSet::new();
    collect_subtree_ids(selected, &mut excluded);
    fn walk(
        elements: &[Element],
        depth: usize,
        excluded: &BTreeSet<String>,
        out: &mut Vec<(String, String)>,
    ) {
        for element in elements {
            if let Element::Container(container) = element {
                if !excluded.contains(&container.id) {
                    out.push((
                        container.id.clone(),
                        format!("{}{}", "· ".repeat(depth), container.id),
                    ));
                }
                walk(&container.children, depth + 1, excluded, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(elements, 0, &excluded, &mut out);
    out
}

/// Deepest container under skin-space point `(x, y)` that element `id` could
/// be dragged into (Tauri `findDropTarget`): containers in the element's own
/// subtree are excluded, ties at the same depth prefer the smaller area, and
/// `None` is returned when the hit is the element's current parent (or empty
/// root space) so an ordinary drag inside a container never reparents.
fn find_container_drop_target(elements: &[Element], id: &str, x: f32, y: f32) -> Option<String> {
    let selected = find_element(elements, id)?;
    let current_parent = parent_container_id(elements, id);
    let mut excluded = BTreeSet::new();
    collect_subtree_ids(selected, &mut excluded);
    fn walk(
        elements: &[Element],
        depth: usize,
        offset: [f32; 2],
        excluded: &BTreeSet<String>,
        x: f32,
        y: f32,
        best: &mut Option<(String, usize, f32)>,
    ) {
        for element in elements {
            let rect = element.rect();
            let abs = [rect[0] + offset[0], rect[1] + offset[1], rect[2], rect[3]];
            if let Element::Container(container) = element {
                if !excluded.contains(&container.id)
                    && x >= abs[0]
                    && x <= abs[0] + abs[2]
                    && y >= abs[1]
                    && y <= abs[1] + abs[3]
                {
                    let area = abs[2] * abs[3];
                    let better = match best {
                        None => true,
                        Some((_, best_depth, best_area)) => {
                            depth > *best_depth || (depth == *best_depth && area < *best_area)
                        }
                    };
                    if better {
                        *best = Some((container.id.clone(), depth, area));
                    }
                }
                walk(
                    &container.children,
                    depth + 1,
                    [abs[0], abs[1]],
                    excluded,
                    x,
                    y,
                    best,
                );
            }
        }
    }
    let mut best: Option<(String, usize, f32)> = None;
    walk(elements, 0, [0.0, 0.0], &excluded, x, y, &mut best);
    match best {
        Some((target, _, _)) if Some(target.as_str()) != current_parent.as_deref() => Some(target),
        _ => None,
    }
}

/// Removes `id` from wherever it sits in the element tree and returns it.
fn take_element(elements: &mut Vec<Element>, id: &str) -> Option<Element> {
    if let Some(index) = elements.iter().position(|element| element.id() == id) {
        return Some(elements.remove(index));
    }
    for element in elements.iter_mut() {
        if let Element::Container(container) = element {
            if let Some(found) = take_element(&mut container.children, id) {
                return Some(found);
            }
        }
    }
    None
}

/// Web `clampMove`: rounds, keeps at least 8×8 and clamps size position into
/// the new parent bounds (a larger size shrinks to the parent).
fn clamp_move_rect(rect: [f32; 4], width: f32, height: f32) -> [f32; 4] {
    let w = rect[2].round().max(8.0).min(width);
    let h = rect[3].round().max(8.0).min(height);
    let x = rect[0].round().max(0.0).min((width - w).max(0.0));
    let y = rect[1].round().max(0.0).min((height - h).max(0.0));
    [x, y, w, h]
}

/// Web `clampRectToBounds`: rounds, minimum 1 px and clamps into the parent
/// (used when a moved container re-clamps its children).
fn clamp_child_rect(rect: [f32; 4], width: f32, height: f32) -> [f32; 4] {
    let w = rect[2].round().max(1.0).min(width.round().max(1.0));
    let h = rect[3].round().max(1.0).min(height.round().max(1.0));
    let x = rect[0].round().max(0.0).min(((width - w).floor()).max(0.0));
    let y = rect[1]
        .round()
        .max(0.0)
        .min(((height - h).floor()).max(0.0));
    [x, y, w, h]
}

fn clamp_children_to_bounds(children: &mut [Element], width: f32, height: f32) {
    for child in children {
        let rect = clamp_child_rect(child.rect(), width, height);
        child.set_rect(rect);
        if let Element::Container(container) = child {
            clamp_children_to_bounds(&mut container.children, rect[2], rect[3]);
        }
    }
}

/// Canonical anchor edges in the web `ANCHOR_EDGES` order
/// (`left`, `top`, `right`, `bottom`), dropping duplicates.
fn anchor_ordered_edges(anchor: &Anchor) -> Vec<AnchorEdge> {
    [
        AnchorEdge::Left,
        AnchorEdge::Top,
        AnchorEdge::Right,
        AnchorEdge::Bottom,
    ]
    .into_iter()
    .filter(|edge| anchor.has(*edge))
    .collect()
}

/// Normalizes an edge list to canonical order (web `normalizeAnchor`).
fn normalize_anchor(edges: &[AnchorEdge]) -> Anchor {
    let unordered = Anchor(edges.to_vec());
    Anchor(anchor_ordered_edges(&unordered))
}

/// Toggles one anchor edge, normalizing the result (web `toggleAnchor`).
fn toggle_anchor_edge(anchor: &Anchor, edge: AnchorEdge) -> Anchor {
    let mut edges = anchor_ordered_edges(anchor);
    if let Some(index) = edges.iter().position(|item| *item == edge) {
        edges.remove(index);
    } else {
        edges.push(edge);
    }
    normalize_anchor(&edges)
}

/// Human summary of an anchor's resize behavior, matching web `anchorSummary`.
fn anchor_summary(anchor: &Anchor) -> String {
    let left = anchor.left();
    let right = anchor.right();
    let top = anchor.top();
    let bottom = anchor.bottom();
    let horizontal = if left && right {
        "가로 늘이기"
    } else if right {
        "오른쪽 고정"
    } else if left {
        "왼쪽 고정"
    } else {
        "가로 가운데"
    };
    let vertical = if top && bottom {
        "세로 늘이기"
    } else if bottom {
        "아래 고정"
    } else if top {
        "위 고정"
    } else {
        "세로 가운데"
    };
    format!("{horizontal} · {vertical}")
}

/// Replaces an element's anchor (every element variant carries one).
fn set_element_anchor(element: &mut Element, anchor: Anchor) {
    match element {
        Element::Image(item) => item.anchor = anchor,
        Element::Text(item) => item.anchor = anchor,
        Element::Button(item) => item.anchor = anchor,
        Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
            item.anchor = anchor
        }
        Element::CoverArt(item) => item.anchor = anchor,
        Element::Spectrum(item) => item.anchor = anchor,
        Element::VuMeter(item) => item.anchor = anchor,
        Element::Animator(item) => item.anchor = anchor,
        Element::Container(item) => item.anchor = anchor,
    }
}

/// Optional skin metadata (author / description): trimmed, empty clears to
/// `None` (web `setAuthor` / `setDescription`).
fn optional_meta_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Next authored skin dimension for a width (axis 0, 120–4000 px) or height
/// (axis 1, 60–4000 px) step, rounded (web `setSkinSize`).
fn next_skin_dimension(current: f32, axis: usize, delta: f32) -> f32 {
    let (min, max) = if axis == 0 {
        (120.0, 4000.0)
    } else {
        (60.0, 4000.0)
    };
    (current + delta).clamp(min, max).round()
}

/// Re-flows top-level elements when the authored skin size changes (web
/// `setSkinSize`): `resize_children` by anchors, then clamp into the new root.
fn resize_skin_draft(elements: &mut [Element], old: (f32, f32), new: (f32, f32)) {
    skin_core::layout::resize_children(elements, old, new);
    clamp_children_to_bounds(elements, new.0, new.1);
}

/// Size a skin is rendered at in the player stage (web `SkinRenderer`):
/// responsive skins stretch their width to the stage (never below the authored
/// size) and keep the authored height; fixed (`responsive: false`) skins stay
/// at their authored size.
fn responsive_skin_size(skin: &SkinModel, stage_width: f32) -> [f32; 2] {
    let authored = [skin.size.width, skin.size.height];
    if !skin.responsive {
        return authored;
    }
    [stage_width.max(authored[0]), authored[1]]
}

/// Moves element `id` to the skin root (`target == None`) or into container
/// `target`, keeping its absolute position where it fits and clamping the rect
/// into the new parent's bounds (a moved container also re-clamps its
/// children). Mirrors the web SkinEditor `moveSelectedTo`; returns `Ok(false)`
/// when the element already sits in the target parent.
fn move_element_to_parent(
    elements: &mut Vec<Element>,
    skin_size: [f32; 2],
    id: &str,
    target: Option<&str>,
) -> Result<bool, String> {
    if find_element(elements, id).is_none() {
        return Err(format!("요소를 찾을 수 없습니다: {id}"));
    }
    let current_parent = parent_container_id(elements, id);
    if current_parent.as_deref() == target {
        return Ok(false);
    }
    if let Some(target_id) = target {
        if target_id == id
            || element_ancestor_ids(elements, target_id)
                .iter()
                .any(|ancestor| ancestor == id)
        {
            return Err("자기 자신이나 하위 컨테이너로는 이동할 수 없습니다".to_string());
        }
        if !matches!(
            find_element(elements, target_id),
            Some(Element::Container(_))
        ) {
            return Err(format!("대상 컨테이너를 찾을 수 없습니다: {target_id}"));
        }
    }
    let Some(abs) = absolute_rect_for(elements, id) else {
        return Err(format!("요소를 찾을 수 없습니다: {id}"));
    };
    let (parent_w, parent_h, origin_x, origin_y) = match target {
        Some(target_id) => {
            let size = match find_element(elements, target_id) {
                Some(Element::Container(container)) => [container.rect[2], container.rect[3]],
                _ => return Err(format!("대상 컨테이너를 찾을 수 없습니다: {target_id}")),
            };
            let target_abs = absolute_rect_for(elements, target_id).unwrap_or([0.0, 0.0, 0.0, 0.0]);
            (size[0], size[1], target_abs[0], target_abs[1])
        }
        None => (skin_size[0], skin_size[1], 0.0, 0.0),
    };
    let Some(mut element) = take_element(elements, id) else {
        return Err(format!("요소를 찾을 수 없습니다: {id}"));
    };
    let rect = clamp_move_rect(
        [abs[0] - origin_x, abs[1] - origin_y, abs[2], abs[3]],
        parent_w,
        parent_h,
    );
    element.set_rect(rect);
    if let Element::Container(container) = &mut element {
        clamp_children_to_bounds(&mut container.children, rect[2], rect[3]);
    }
    match target {
        Some(target_id) => match find_element_mut(elements, target_id) {
            Some(Element::Container(target_container)) => target_container.children.push(element),
            _ => return Err(format!("대상 컨테이너를 찾을 수 없습니다: {target_id}")),
        },
        None => elements.push(element),
    }
    Ok(true)
}

/// Re-maps theme token references missing from the target draft to an
/// available token (dropping the reference when the target has no tokens),
/// mirroring the web SkinEditor's `remapTemplateTokens`.
fn remap_template_tokens(element: &mut Element, colors: &[String], fonts: &[String]) {
    fn pick(token: &mut Option<String>, available: &[String]) {
        if let Some(current) = token.as_ref() {
            if !available.iter().any(|item| item == current) {
                *token = available.first().cloned();
            }
        }
    }
    fn slider_style(style: &mut Option<skin_core::SliderStyle>, colors: &[String]) {
        if let Some(style) = style.as_mut() {
            pick(&mut style.track_color, colors);
            pick(&mut style.fill_color, colors);
            pick(&mut style.thumb_color, colors);
        }
    }
    match element {
        Element::Image(item) => {
            pick(&mut item.color, colors);
            pick(&mut item.color_playing, colors);
            pick(&mut item.color_paused, colors);
        }
        Element::Text(item) => {
            if let Some(style) = item.style.as_mut() {
                pick(&mut style.color, colors);
                pick(&mut style.font, fonts);
            }
        }
        Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
            slider_style(&mut item.style, colors);
        }
        Element::Spectrum(item) => {
            if let Some(style) = item.style.as_mut() {
                pick(&mut style.low_color, colors);
                pick(&mut style.high_color, colors);
            }
        }
        Element::VuMeter(item) => {
            if let Some(style) = item.style.as_mut() {
                pick(&mut style.low_color, colors);
                pick(&mut style.mid_color, colors);
                pick(&mut style.high_color, colors);
                pick(&mut style.off_color, colors);
                pick(&mut style.peak_color, colors);
            }
        }
        Element::Container(item) => {
            for child in &mut item.children {
                remap_template_tokens(child, colors, fonts);
            }
        }
        _ => {}
    }
}

/// Inserts a saved custom template container into the selected container, its
/// parent container or the root list: fresh unique ids for the whole subtree,
/// token references remapped to the draft's theme, centered in the parent and
/// scaled down proportionally when the parent is smaller than the template.
/// Returns the new root element id.
fn insert_custom_template(
    draft: &mut SkinModel,
    template: &app_core::CustomTemplate,
    selected_id: Option<&str>,
) -> Result<String, String> {
    let mut element: Element = serde_json::from_value(template.element.clone())
        .map_err(|error| format!("사용자 템플릿이 컨테이너(Container)가 아닙니다: {error}"))?;
    let Element::Container(root) = element else {
        return Err("사용자 템플릿이 컨테이너(Container)가 아닙니다".to_string());
    };
    let mut used = Vec::new();
    collect_element_ids(&draft.elements, &mut used);
    let new_id = next_copy_id(&used, &root.id);
    used.push(new_id.clone());
    element = Element::Container(root);
    set_element_id(&mut element, new_id.clone());
    refresh_subtree_ids(&mut element, &mut used);
    let colors: Vec<String> = draft.theme.colors.keys().cloned().collect();
    let fonts: Vec<String> = draft.theme.fonts.keys().cloned().collect();
    remap_template_tokens(&mut element, &colors, &fonts);
    let Element::Container(mut root) = element else {
        unreachable!("template root stays a container");
    };
    let target_parent = selected_id.and_then(|id| match find_element(&draft.elements, id) {
        Some(Element::Container(_)) => Some(id.to_string()),
        _ => parent_container_id(&draft.elements, id),
    });
    let (parent_w, parent_h) = target_parent
        .as_deref()
        .and_then(|id| match find_element(&draft.elements, id) {
            Some(Element::Container(container)) => Some((container.rect[2], container.rect[3])),
            _ => None,
        })
        .unwrap_or((draft.size.width, draft.size.height));
    let built_w = root.rect[2].max(1.0);
    let built_h = root.rect[3].max(1.0);
    let target_w = built_w.min(parent_w).max(8.0);
    let target_h = built_h.min(parent_h).max(8.0);
    if target_w < built_w || target_h < built_h {
        let zoom = (target_w / built_w)
            .min(target_h / built_h)
            .clamp(0.05, 1.0);
        let mut scaled = Element::Container(root);
        scale_element_for_preview(&mut scaled, zoom, &draft.theme.fonts);
        let Element::Container(updated) = scaled else {
            unreachable!("scaled template stays a container");
        };
        root = updated;
    }
    let x = ((parent_w - target_w) / 2.0)
        .round()
        .clamp(0.0, (parent_w - target_w).max(0.0));
    let y = ((parent_h - target_h) / 2.0)
        .round()
        .clamp(0.0, (parent_h - target_h).max(0.0));
    root.rect = [x, y, target_w.round(), target_h.round()];
    let element = Element::Container(root);
    if let Some(parent_id) = target_parent {
        if let Some(Element::Container(parent)) = find_element_mut(&mut draft.elements, &parent_id)
        {
            parent.children.push(element);
            return Ok(new_id);
        }
    }
    draft.elements.push(element);
    Ok(new_id)
}

/// Clones an element (with its subtree for containers) into the same parent
/// right after the original, giving every copy a fresh unique id, nudging it
/// +8/+8 px inside the parent and returning the new root id.
fn duplicate_element(
    elements: &mut Vec<Element>,
    id: &str,
    parent_size: [f32; 2],
) -> Option<String> {
    let original = find_element(elements, id)?.clone();
    let mut used = Vec::new();
    collect_element_ids(elements, &mut used);
    let mut copy = original;
    let new_id = next_copy_id(&used, id);
    used.push(new_id.clone());
    let mut rect = copy.rect();
    rect[0] = (rect[0] + 8.0)
        .min((parent_size[0] - rect[2]).max(0.0))
        .max(0.0);
    rect[1] = (rect[1] + 8.0)
        .min((parent_size[1] - rect[3]).max(0.0))
        .max(0.0);
    copy.set_rect(rect);
    set_element_id(&mut copy, new_id.clone());
    refresh_subtree_ids(&mut copy, &mut used);
    insert_sibling_after(elements, id, copy);
    Some(new_id)
}

fn rename_element(elements: &mut [Element], old_id: &str, new_id: &str) -> bool {
    if old_id == new_id || !valid_element_id(new_id) || find_element(elements, new_id).is_some() {
        return false;
    }
    let Some(element) = find_element_mut(elements, old_id) else {
        return false;
    };
    set_element_id(element, new_id.to_string());
    true
}

/// Keeps the resource's folder/stem and swaps the extension, e.g.
/// `assets/bg.svg` + `png` -> `assets/bg.png`.
fn replacement_asset_src(old_src: &str, new_ext: &str) -> String {
    let ext = new_ext.trim_start_matches('.').to_ascii_lowercase();
    let path = std::path::Path::new(old_src);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("asset");
    match parent {
        Some(parent) => format!(
            "{}/{}.{ext}",
            parent.to_string_lossy().replace('\\', "/"),
            stem
        ),
        None => format!("{stem}.{ext}"),
    }
}

/// Builds a zoomed copy of the draft for the Skin Maker preview: rects, radii,
/// gaps, slider metrics and text font sizes are multiplied by `zoom` so the
/// canvas can zoom without touching the edited coordinates.
fn scale_skin_preview(skin: &SkinModel, zoom: f32) -> SkinModel {
    let zoom = zoom.clamp(0.25, 4.0);
    let mut scaled = skin.clone();
    scaled.size.width = scaled_value(scaled.size.width, zoom);
    scaled.size.height = scaled_value(scaled.size.height, zoom);
    let fonts = skin.theme.fonts.clone();
    for element in &mut scaled.elements {
        scale_element_for_preview(element, zoom, &fonts);
    }
    scaled
}

fn scaled_value(value: f32, zoom: f32) -> f32 {
    (value * zoom * 100.0).round() / 100.0
}

fn scale_element_for_preview(element: &mut Element, zoom: f32, fonts: &BTreeMap<String, String>) {
    let rect = element.rect();
    element.set_rect([
        scaled_value(rect[0], zoom),
        scaled_value(rect[1], zoom),
        scaled_value(rect[2], zoom),
        scaled_value(rect[3], zoom),
    ]);
    match element {
        Element::Image(item) => {
            if let Some(radius) = &mut item.radius {
                *radius = scaled_value(*radius, zoom);
            }
            if let Some(inset) = &mut item.inset {
                for value in inset.iter_mut() {
                    *value = scaled_value(*value, zoom);
                }
            }
        }
        Element::Text(item) => {
            let style = item.style.get_or_insert_with(Default::default);
            let token_size = style
                .font
                .as_deref()
                .and_then(|token| fonts.get(token))
                .map(|raw| parse_font(Some(raw)).size)
                .unwrap_or_else(|| parse_font(None).size);
            let size = style.font_size.unwrap_or(token_size);
            style.font_size = Some(scaled_value(size, zoom).clamp(4.0, 400.0));
        }
        Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
            if let Some(style) = item.style.as_mut() {
                if let Some(value) = &mut style.thumb_size {
                    *value = scaled_value(*value, zoom);
                }
                if let Some(value) = &mut style.track_height {
                    *value = scaled_value(*value, zoom);
                }
            }
        }
        Element::CoverArt(item) => {
            if let Some(radius) = &mut item.radius {
                *radius = scaled_value(*radius, zoom);
            }
        }
        Element::Spectrum(item) => {
            if let Some(style) = item.style.as_mut() {
                if let Some(gap) = &mut style.gap {
                    *gap = scaled_value(*gap, zoom);
                }
            }
        }
        Element::VuMeter(item) => {
            if let Some(style) = item.style.as_mut() {
                if let Some(gap) = &mut style.gap {
                    *gap = scaled_value(*gap, zoom);
                }
            }
        }
        Element::Container(item) => {
            if let Some(radius) = &mut item.radius {
                *radius = scaled_value(*radius, zoom);
            }
            for child in &mut item.children {
                scale_element_for_preview(child, zoom, fonts);
            }
        }
        _ => {}
    }
}

fn custom_track_color_luminance(hex: &str) -> Option<f32> {
    let raw = hex.trim().strip_prefix('#')?;
    if raw.len() != 6 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(raw, 16).ok()?;
    Some(relative_luminance(value))
}

/// Built-in panel layout presets (same ids/labels/descriptions as the Tauri
/// `LayoutMenu` / `LAYOUT_PRESETS`).
const LAYOUT_PRESET_INFO: [(&str, &str, &str); 6] = [
    (
        "default",
        "기본",
        "라이브러리 왼쪽 · 플레이어 위 / 재생목록 아래",
    ),
    (
        "player-top",
        "플레이어 상단",
        "플레이어 전체 너비 · 아래 [라이브러리][재생목록]",
    ),
    (
        "player-top-library-right",
        "플레이어 상단 · 라이브러리 우측",
        "플레이어 전체 너비 · 아래 [재생목록][라이브러리 우측]",
    ),
    (
        "player-bottom",
        "플레이어 하단",
        "아래 플레이어 전체 너비 · 위 [라이브러리][재생목록]",
    ),
    (
        "player-bottom-library-right",
        "플레이어 하단 · 라이브러리 우측",
        "아래 플레이어 전체 너비 · 위 [재생목록][라이브러리 우측]",
    ),
    (
        "library-right",
        "라이브러리 오른쪽",
        "플레이어·재생목록 왼쪽 · 라이브러리 오른쪽",
    ),
];

fn layout_preset_label(preset: &str) -> &'static str {
    LAYOUT_PRESET_INFO
        .iter()
        .find(|(id, _, _)| *id == preset)
        .map(|(_, label, _)| *label)
        .unwrap_or("사용자 지정")
}

fn layout_panel(panel: PanelId, hidden: bool) -> LayoutNode {
    LayoutNode::Panel { panel, hidden }
}

fn layout_split(
    direction: LayoutDirection,
    sizes: Vec<LayoutSize>,
    children: Vec<LayoutNode>,
) -> LayoutNode {
    LayoutNode::Split {
        direction,
        sizes,
        children,
    }
}

fn layout_tree_panel_hidden(node: &LayoutNode, panel: PanelId) -> bool {
    match node {
        LayoutNode::Panel {
            panel: current,
            hidden,
        } => *current == panel && *hidden,
        LayoutNode::Split { children, .. } => children
            .iter()
            .any(|child| layout_tree_panel_hidden(child, panel)),
    }
}

fn layout_tree_contains_panel(node: &LayoutNode, panel: PanelId) -> bool {
    match node {
        LayoutNode::Panel { panel: current, .. } => *current == panel,
        LayoutNode::Split { children, .. } => children
            .iter()
            .any(|child| layout_tree_contains_panel(child, panel)),
    }
}

fn layout_tree_panel_size(node: &LayoutNode, panel: PanelId) -> Option<LayoutSize> {
    match node {
        LayoutNode::Panel { .. } => None,
        LayoutNode::Split {
            sizes, children, ..
        } => {
            for (index, child) in children.iter().enumerate() {
                match child {
                    LayoutNode::Panel { panel: current, .. } if *current == panel => {
                        return sizes.get(index).copied();
                    }
                    LayoutNode::Panel { .. } => {}
                    LayoutNode::Split { .. } => {
                        if let Some(size) = layout_tree_panel_size(child, panel) {
                            return Some(size);
                        }
                    }
                }
            }
            None
        }
    }
}

/// Port of the web `layoutForPreset`: moves the three panels into the preset
/// arrangement while keeping the current hidden flags and library width.
/// Unknown preset ids fall back to the default arrangement.
fn layout_for_preset(preset: &str, current: &LayoutConfig) -> LayoutConfig {
    let library_hidden = layout_tree_panel_hidden(&current.root, PanelId::Library);
    let player_hidden = layout_tree_panel_hidden(&current.root, PanelId::Player);
    let playlist_hidden = layout_tree_panel_hidden(&current.root, PanelId::Playlist);
    let library_size = match layout_tree_panel_size(&current.root, PanelId::Library) {
        Some(LayoutSize::Px(px)) if px.is_finite() => {
            LayoutSize::Px(px.clamp(app_core::MIN_LIBRARY_WIDTH, app_core::MAX_LIBRARY_WIDTH))
        }
        _ => LayoutSize::Px(app_core::DEFAULT_LIBRARY_WIDTH),
    };
    let player_size = LayoutSize::Auto;
    let panes = || {
        (
            layout_panel(PanelId::Player, player_hidden),
            layout_panel(PanelId::Library, library_hidden),
            layout_panel(PanelId::Playlist, playlist_hidden),
        )
    };
    let (preset_id, root) = match preset {
        "player-top" => {
            let (player, library, playlist) = panes();
            (
                "player-top",
                layout_split(
                    LayoutDirection::Column,
                    vec![player_size, LayoutSize::Fill],
                    vec![
                        player,
                        layout_split(
                            LayoutDirection::Row,
                            vec![library_size, LayoutSize::Fill],
                            vec![library, playlist],
                        ),
                    ],
                ),
            )
        }
        "player-top-library-right" => {
            let (player, library, playlist) = panes();
            (
                "player-top-library-right",
                layout_split(
                    LayoutDirection::Column,
                    vec![player_size, LayoutSize::Fill],
                    vec![
                        player,
                        layout_split(
                            LayoutDirection::Row,
                            vec![LayoutSize::Fill, library_size],
                            vec![playlist, library],
                        ),
                    ],
                ),
            )
        }
        "player-bottom" => {
            let (player, library, playlist) = panes();
            (
                "player-bottom",
                layout_split(
                    LayoutDirection::Column,
                    vec![LayoutSize::Fill, player_size],
                    vec![
                        layout_split(
                            LayoutDirection::Row,
                            vec![library_size, LayoutSize::Fill],
                            vec![library, playlist],
                        ),
                        player,
                    ],
                ),
            )
        }
        "player-bottom-library-right" => {
            let (player, library, playlist) = panes();
            (
                "player-bottom-library-right",
                layout_split(
                    LayoutDirection::Column,
                    vec![LayoutSize::Fill, player_size],
                    vec![
                        layout_split(
                            LayoutDirection::Row,
                            vec![LayoutSize::Fill, library_size],
                            vec![playlist, library],
                        ),
                        player,
                    ],
                ),
            )
        }
        "library-right" => {
            let (player, library, playlist) = panes();
            (
                "library-right",
                layout_split(
                    LayoutDirection::Row,
                    vec![LayoutSize::Fill, library_size],
                    vec![
                        layout_split(
                            LayoutDirection::Column,
                            vec![player_size, LayoutSize::Fill],
                            vec![player, playlist],
                        ),
                        library,
                    ],
                ),
            )
        }
        _ => {
            let (player, library, playlist) = panes();
            (
                "default",
                layout_split(
                    LayoutDirection::Row,
                    vec![library_size, LayoutSize::Fill],
                    vec![
                        library,
                        layout_split(
                            LayoutDirection::Column,
                            vec![player_size, LayoutSize::Fill],
                            vec![player, playlist],
                        ),
                    ],
                ),
            )
        }
    };
    LayoutConfig {
        version: LAYOUT_VERSION,
        preset: preset_id.to_string(),
        root,
    }
}

/// True when the layout gives the player panel the full window width (the
/// `player-top*` / `player-bottom*` presets put the player directly in the
/// root column, so the library does not sit beside it).
fn layout_player_full_width(node: &LayoutNode) -> bool {
    match node {
        LayoutNode::Panel {
            panel: PanelId::Player,
            ..
        } => true,
        LayoutNode::Split {
            direction: LayoutDirection::Column,
            children,
            ..
        } => children.iter().any(layout_player_full_width),
        _ => false,
    }
}

/// Sidebar placement for the views that render a sidebar + content split
/// (Player layout tree, Theme Gallery, Plugin Market): Skin Maker is a
/// full-window editor without a sidebar, every other view follows the layout
/// tree's library side.
fn non_player_sidebar_on_right(view: MarketView, root: &LayoutNode) -> bool {
    view != MarketView::Editor && layout_library_on_right(root)
}

/// True when the library panel sits to the right of another visible panel in
/// its row (so the splitter is on its left edge and drags invert).
fn layout_library_on_right(node: &LayoutNode) -> bool {
    fn visit(node: &LayoutNode) -> Option<bool> {
        match node {
            LayoutNode::Panel { panel, .. } => (*panel == PanelId::Library).then_some(false),
            LayoutNode::Split {
                direction,
                children,
                ..
            } => {
                let index = children
                    .iter()
                    .position(|child| layout_tree_contains_panel(child, PanelId::Library))?;
                if *direction == LayoutDirection::Row && index > 0 {
                    return Some(true);
                }
                visit(&children[index])
            }
        }
    }
    visit(node).unwrap_or(false)
}

/// Splitter preview width: drag delta from the starting width (multiplied by
/// `sign`, -1 when the sidebar is on the right), rounded to whole pixels and
/// clamped to `AppCore`'s 220..560 library range.
fn clamped_sidebar_width(start_width: f32, start_x: f32, mouse_x: f32, sign: f32) -> f32 {
    (start_width + sign * (mouse_x - start_x))
        .round()
        .clamp(app_core::MIN_LIBRARY_WIDTH, app_core::MAX_LIBRARY_WIDTH)
}

/// Pointer position of a mouse click (None for keyboard/touch activation).
fn click_event_position(event: &ClickEvent) -> Option<(f32, f32)> {
    match event {
        ClickEvent::Mouse(click) => {
            Some((click.up.position.x.as_f32(), click.up.position.y.as_f32()))
        }
        _ => None,
    }
}

fn clamp_menu_position(
    x: f32,
    y: f32,
    menu_w: f32,
    menu_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let max_x = (viewport_w - menu_w - 8.0).max(8.0);
    let max_y = (viewport_h - menu_h - 8.0).max(8.0);
    (x.clamp(8.0, max_x), y.clamp(8.0, max_y))
}

fn explorer_select_arg(path: &str) -> String {
    format!("/select,\"{}\"", path.replace('"', ""))
}

fn appearance_target(key: &str) -> Option<(AppearanceScope, bool)> {
    match key {
        "library-title" => Some((AppearanceScope::Library, true)),
        "library-track" => Some((AppearanceScope::Library, false)),
        "playlist-title" => Some((AppearanceScope::Playlist, true)),
        "playlist-track" => Some((AppearanceScope::Playlist, false)),
        _ => None,
    }
}

fn appearance_color_key(scope: AppearanceScope, is_title: bool) -> &'static str {
    match (scope, is_title) {
        (AppearanceScope::Library, true) => "library-title",
        (AppearanceScope::Library, false) => "library-track",
        (AppearanceScope::Playlist, true) => "playlist-title",
        (AppearanceScope::Playlist, false) => "playlist-track",
    }
}

/// Normalizes user-typed hex colors: `#RGB`, `RGB`, `#RRGGBB` or `RRGGBB`
/// (case-insensitive) become lowercase `#rrggbb`.
fn normalize_hex_input(value: &str) -> Option<String> {
    let raw = value.trim().trim_start_matches('#');
    let hex = match raw.len() {
        3 => raw.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => raw.to_string(),
        _ => return None,
    };
    if !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// Moves `dragged` to the slot of `target` (same semantics as the queue's
/// `move_track`: remove + insert at the target index). Case-insensitive paths;
/// returns `None` when either path is missing or they are the same entry.
fn reorder_path_order(order: &[String], dragged: &str, target: &str) -> Option<Vec<String>> {
    let from = order
        .iter()
        .position(|path| path.eq_ignore_ascii_case(dragged))?;
    let to = order
        .iter()
        .position(|path| path.eq_ignore_ascii_case(target))?;
    if from == to {
        return None;
    }
    let mut next = order.to_vec();
    let item = next.remove(from);
    next.insert(to, item);
    Some(next)
}

fn next_color_token_name(colors: &BTreeMap<String, String>) -> String {
    for index in 1..10_000 {
        let candidate = format!("color-{index}");
        if !colors.contains_key(&candidate) {
            return candidate;
        }
    }
    "color-new".to_string()
}

fn valid_skin_color(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && parse_css_color(trimmed).is_some()
}

/// Number of element color slots that reference `token` (Image color tokens,
/// text color, slider track/fill/thumb colors, spectrum/VU meter colors).
fn color_token_usage_count(elements: &[Element], token: &str) -> usize {
    let is_token = |value: Option<&str>| value.is_some_and(|value| value == token);
    elements
        .iter()
        .map(|element| match element {
            Element::Image(item) => {
                usize::from(item.color.as_deref() == Some(token))
                    + usize::from(item.color_playing.as_deref() == Some(token))
                    + usize::from(item.color_paused.as_deref() == Some(token))
            }
            Element::Text(item) => usize::from(is_token(
                item.style.as_ref().and_then(|style| style.color.as_deref()),
            )),
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => item
                .style
                .as_ref()
                .map(|style| {
                    usize::from(is_token(style.track_color.as_deref()))
                        + usize::from(is_token(style.fill_color.as_deref()))
                        + usize::from(is_token(style.thumb_color.as_deref()))
                })
                .unwrap_or(0),
            Element::Spectrum(item) => item
                .style
                .as_ref()
                .map(|style| {
                    usize::from(is_token(style.low_color.as_deref()))
                        + usize::from(is_token(style.high_color.as_deref()))
                })
                .unwrap_or(0),
            Element::VuMeter(item) => item
                .style
                .as_ref()
                .map(|style| {
                    [
                        style.low_color.as_deref(),
                        style.mid_color.as_deref(),
                        style.high_color.as_deref(),
                        style.off_color.as_deref(),
                        style.peak_color.as_deref(),
                    ]
                    .into_iter()
                    .filter(|value| is_token(*value))
                    .count()
                })
                .unwrap_or(0),
            Element::Container(item) => color_token_usage_count(&item.children, token),
            _ => 0,
        })
        .sum()
}

fn resource_key_slug(stem: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug.truncate(40);
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "resource".to_string()
    } else {
        slug
    }
}

fn unique_resource_key(resources: &BTreeMap<String, skin_core::Resource>, base: &str) -> String {
    if !resources.contains_key(base) {
        return base.to_string();
    }
    for index in 2..10_000 {
        let candidate = format!("{base}-{index}");
        if !resources.contains_key(&candidate) {
            return candidate;
        }
    }
    format!("{base}-new")
}

/// Number of element slots that reference resource `key`: Image resources,
/// Button default/hover/pressed/disabled/alternate resources, Slider/SeekBar/
/// Knob track/fill/thumb/cap resources and Animator strips.
fn resource_usage_count(elements: &[Element], key: &str) -> usize {
    let is_key = |value: Option<&str>| value.is_some_and(|value| value == key);
    elements
        .iter()
        .map(|element| match element {
            Element::Image(item) => usize::from(is_key(item.resource.as_deref())),
            Element::Button(item) => {
                usize::from(item.resource == key)
                    + usize::from(is_key(item.hover_resource.as_deref()))
                    + usize::from(is_key(item.pressed_resource.as_deref()))
                    + usize::from(is_key(item.disabled_resource.as_deref()))
                    + usize::from(
                        item.alternate
                            .as_ref()
                            .is_some_and(|alternate| alternate.resource == key),
                    )
            }
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => item
                .style
                .as_ref()
                .map(|style| {
                    usize::from(is_key(style.track_resource.as_deref()))
                        + usize::from(is_key(style.fill_resource.as_deref()))
                        + usize::from(is_key(style.thumb_resource.as_deref()))
                        + usize::from(is_key(style.cap_resource.as_deref()))
                })
                .unwrap_or(0),
            Element::Animator(item) => usize::from(item.resource == key),
            Element::Container(item) => resource_usage_count(&item.children, key),
            _ => 0,
        })
        .sum()
}

/// Renames every element color slot that references `old` to `new` and
/// returns how many slots changed.
fn rename_color_token_refs(elements: &mut [Element], old: &str, new: &str) -> usize {
    fn rename(slot: &mut Option<String>, old: &str, new: &str) -> usize {
        if slot.as_deref() == Some(old) {
            *slot = Some(new.to_string());
            1
        } else {
            0
        }
    }
    let mut updated = 0usize;
    for element in elements {
        match element {
            Element::Image(item) => {
                updated += rename(&mut item.color, old, new);
                updated += rename(&mut item.color_playing, old, new);
                updated += rename(&mut item.color_paused, old, new);
            }
            Element::Text(item) => {
                if let Some(style) = item.style.as_mut() {
                    updated += rename(&mut style.color, old, new);
                }
            }
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
                if let Some(style) = item.style.as_mut() {
                    updated += rename(&mut style.track_color, old, new);
                    updated += rename(&mut style.fill_color, old, new);
                    updated += rename(&mut style.thumb_color, old, new);
                }
            }
            Element::Spectrum(item) => {
                if let Some(style) = item.style.as_mut() {
                    updated += rename(&mut style.low_color, old, new);
                    updated += rename(&mut style.high_color, old, new);
                }
            }
            Element::VuMeter(item) => {
                if let Some(style) = item.style.as_mut() {
                    updated += rename(&mut style.low_color, old, new);
                    updated += rename(&mut style.mid_color, old, new);
                    updated += rename(&mut style.high_color, old, new);
                    updated += rename(&mut style.off_color, old, new);
                    updated += rename(&mut style.peak_color, old, new);
                }
            }
            Element::Container(item) => {
                updated += rename_color_token_refs(&mut item.children, old, new);
            }
            _ => {}
        }
    }
    updated
}

/// Renames every element resource reference from `old` to `new` and returns
/// how many slots changed.
fn rename_resource_refs(elements: &mut [Element], old: &str, new: &str) -> usize {
    fn rename(slot: &mut Option<String>, old: &str, new: &str) -> usize {
        if slot.as_deref() == Some(old) {
            *slot = Some(new.to_string());
            1
        } else {
            0
        }
    }
    let mut updated = 0usize;
    for element in elements {
        match element {
            Element::Image(item) => {
                updated += rename(&mut item.resource, old, new);
            }
            Element::Button(item) => {
                if item.resource == old {
                    item.resource = new.to_string();
                    updated += 1;
                }
                updated += rename(&mut item.hover_resource, old, new);
                updated += rename(&mut item.pressed_resource, old, new);
                updated += rename(&mut item.disabled_resource, old, new);
                if let Some(alternate) = item.alternate.as_mut() {
                    if alternate.resource == old {
                        alternate.resource = new.to_string();
                        updated += 1;
                    }
                }
            }
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => {
                if let Some(style) = item.style.as_mut() {
                    updated += rename(&mut style.track_resource, old, new);
                    updated += rename(&mut style.fill_resource, old, new);
                    updated += rename(&mut style.thumb_resource, old, new);
                    updated += rename(&mut style.cap_resource, old, new);
                }
            }
            Element::Animator(item) => {
                if item.resource == old {
                    item.resource = new.to_string();
                    updated += 1;
                }
            }
            Element::Container(item) => {
                updated += rename_resource_refs(&mut item.children, old, new);
            }
            _ => {}
        }
    }
    updated
}

#[derive(Clone, Copy)]
struct ElementColorSlot {
    id: &'static str,
    label: &'static str,
}

/// Editable color slots of one element (token or literal CSS color).
fn element_color_slots(element: &Element) -> Vec<ElementColorSlot> {
    match element {
        Element::Image(_) => vec![
            ElementColorSlot {
                id: "color",
                label: "단색",
            },
            ElementColorSlot {
                id: "color_playing",
                label: "재생 중",
            },
            ElementColorSlot {
                id: "color_paused",
                label: "일시정지",
            },
        ],
        Element::Text(_) => vec![ElementColorSlot {
            id: "color",
            label: "글자 색",
        }],
        Element::Slider(_) | Element::SeekBar(_) | Element::Knob(_) => vec![
            ElementColorSlot {
                id: "track",
                label: "트랙",
            },
            ElementColorSlot {
                id: "fill",
                label: "채움",
            },
            ElementColorSlot {
                id: "thumb",
                label: "썸",
            },
        ],
        Element::Spectrum(_) => vec![
            ElementColorSlot {
                id: "low",
                label: "저역 색",
            },
            ElementColorSlot {
                id: "high",
                label: "고역 색",
            },
        ],
        Element::VuMeter(_) => vec![
            ElementColorSlot {
                id: "low",
                label: "저음",
            },
            ElementColorSlot {
                id: "mid",
                label: "중음",
            },
            ElementColorSlot {
                id: "high",
                label: "고음",
            },
            ElementColorSlot {
                id: "off",
                label: "꺼짐",
            },
            ElementColorSlot {
                id: "peak",
                label: "피크",
            },
        ],
        _ => Vec::new(),
    }
}

fn element_color_slot_value(element: &Element, slot: &str) -> Option<String> {
    match (element, slot) {
        (Element::Image(item), "color") => item.color.clone(),
        (Element::Image(item), "color_playing") => item.color_playing.clone(),
        (Element::Image(item), "color_paused") => item.color_paused.clone(),
        (Element::Text(item), "color") => item.style.as_ref().and_then(|style| style.color.clone()),
        (Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item), "track") => item
            .style
            .as_ref()
            .and_then(|style| style.track_color.clone()),
        (Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item), "fill") => item
            .style
            .as_ref()
            .and_then(|style| style.fill_color.clone()),
        (Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item), "thumb") => item
            .style
            .as_ref()
            .and_then(|style| style.thumb_color.clone()),
        (Element::Spectrum(item), "low") => item
            .style
            .as_ref()
            .and_then(|style| style.low_color.clone()),
        (Element::Spectrum(item), "high") => item
            .style
            .as_ref()
            .and_then(|style| style.high_color.clone()),
        (Element::VuMeter(item), "low") => item
            .style
            .as_ref()
            .and_then(|style| style.low_color.clone()),
        (Element::VuMeter(item), "mid") => item
            .style
            .as_ref()
            .and_then(|style| style.mid_color.clone()),
        (Element::VuMeter(item), "high") => item
            .style
            .as_ref()
            .and_then(|style| style.high_color.clone()),
        (Element::VuMeter(item), "off") => item
            .style
            .as_ref()
            .and_then(|style| style.off_color.clone()),
        (Element::VuMeter(item), "peak") => item
            .style
            .as_ref()
            .and_then(|style| style.peak_color.clone()),
        _ => None,
    }
}

fn set_element_color_slot(element: &mut Element, slot: &str, value: Option<String>) -> bool {
    match (element, slot) {
        (Element::Image(item), "color") => item.color = value,
        (Element::Image(item), "color_playing") => item.color_playing = value,
        (Element::Image(item), "color_paused") => item.color_paused = value,
        (Element::Text(item), "color") => {
            if value.is_some() || item.style.is_some() {
                item.style.get_or_insert_with(Default::default).color = value;
            }
        }
        (
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item),
            "track" | "fill" | "thumb",
        ) => {
            if value.is_some() || item.style.is_some() {
                let style = item.style.get_or_insert_with(Default::default);
                match slot {
                    "track" => style.track_color = value,
                    "fill" => style.fill_color = value,
                    _ => style.thumb_color = value,
                }
            }
        }
        (Element::Spectrum(item), "low" | "high") => {
            if value.is_some() || item.style.is_some() {
                let style = item.style.get_or_insert_with(Default::default);
                if slot == "low" {
                    style.low_color = value;
                } else {
                    style.high_color = value;
                }
            }
        }
        (Element::VuMeter(item), "low" | "mid" | "high" | "off" | "peak") => {
            if value.is_some() || item.style.is_some() {
                let style = item.style.get_or_insert_with(Default::default);
                match slot {
                    "low" => style.low_color = value,
                    "mid" => style.mid_color = value,
                    "high" => style.high_color = value,
                    "off" => style.off_color = value,
                    _ => style.peak_color = value,
                }
            }
        }
        _ => return false,
    }
    true
}

/// Accepts an existing theme token name or a literal CSS color.
fn normalize_element_color(raw: &str, skin: &SkinModel) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if skin.theme.colors.contains_key(trimmed) {
        return Some(trimmed.to_string());
    }
    if valid_skin_color(trimmed) {
        return Some(trimmed.to_string());
    }
    None
}

// kernel placeholder
fn valid_skin_asset_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return false;
    }
    let path = std::path::Path::new(trimmed);
    if path.is_absolute() {
        return false;
    }
    let mut parts = 0usize;
    for component in path.components() {
        match component {
            std::path::Component::Normal(_) => parts += 1,
            _ => return false,
        }
    }
    if parts == 0 {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
    )
}

fn unique_element_id(elements: &[Element], prefix: &str) -> String {
    for index in 1..10_000 {
        let candidate = format!("{prefix}-{index}");
        if find_element(elements, &candidate).is_none() {
            return candidate;
        }
    }
    format!("{prefix}-{}", elements.len() + 1)
}

fn editor_default_rect(skin: &SkinModel, width: f32, height: f32) -> [f32; 4] {
    let max_w = skin.size.width.max(4.0);
    let max_h = skin.size.height.max(4.0);
    let w = width.min(max_w).max(4.0);
    let h = height.min(max_h).max(4.0);
    let x = 16.0_f32.min((max_w - w).max(0.0));
    let y = 16.0_f32.min((max_h - h).max(0.0));
    [x, y, w, h]
}

fn create_default_element(kind: &str, id: String, skin: &SkinModel) -> Option<Element> {
    match kind {
        "Text" => {
            let font = skin.theme.fonts.keys().next().cloned();
            let color = skin.theme.colors.keys().next().cloned();
            Some(Element::Text(TextElement {
                id,
                rect: editor_default_rect(skin, 160.0, 26.0),
                anchor: Anchor::default(),
                bind: None,
                text: Some("새 텍스트".to_string()),
                fallback: None,
                style: Some(TextStyle {
                    font,
                    font_size: None,
                    color,
                    align: None,
                    letter_spacing: None,
                    uppercase: None,
                    opacity: None,
                }),
            }))
        }
        "Image" => {
            let color = skin.theme.colors.keys().next().cloned();
            Some(Element::Image(ImageElement {
                id,
                rect: editor_default_rect(skin, 88.0, 88.0),
                anchor: Anchor::default(),
                resource: None,
                color,
                color_playing: None,
                color_paused: None,
                visible_when: None,
                opacity: None,
                radius: Some(8.0),
                inset: None,
            }))
        }
        "Button" => {
            let (resource, _) = skin.resources.iter().next()?;
            Some(Element::Button(ButtonElement {
                id,
                rect: editor_default_rect(skin, 44.0, 44.0),
                anchor: Anchor::default(),
                resource: resource.clone(),
                action: "player.togglePlay".to_string(),
                hover_resource: None,
                pressed_resource: None,
                disabled_resource: None,
                alternate: None,
                tooltip: None,
                disabled_when: None,
                active_when: None,
            }))
        }
        "Container" => Some(Element::Container(ContainerElement {
            id,
            rect: editor_default_rect(skin, 200.0, 90.0),
            anchor: Anchor::default(),
            clip: Some(true),
            radius: Some(8.0),
            children: Vec::new(),
        })),
        _ => None,
    }
}

fn element_parent_list_mut<'a>(
    elements: &'a mut Vec<Element>,
    id: &str,
) -> Option<&'a mut Vec<Element>> {
    if elements.iter().any(|element| element.id() == id) {
        return Some(elements);
    }
    let index = elements.iter().position(|element| {
        element
            .children()
            .is_some_and(|children| find_element(children, id).is_some())
    })?;
    let children = elements[index].children_mut()?;
    element_parent_list_mut(children, id)
}

fn remove_element(elements: &mut Vec<Element>, id: &str) -> bool {
    let Some(list) = element_parent_list_mut(elements, id) else {
        return false;
    };
    let before = list.len();
    list.retain(|element| element.id() != id);
    list.len() != before
}

fn move_element_in_z(elements: &mut Vec<Element>, id: &str, delta: i32) -> bool {
    let Some(list) = element_parent_list_mut(elements, id) else {
        return false;
    };
    let Some(index) = list.iter().position(|element| element.id() == id) else {
        return false;
    };
    let target = index as i32 + delta;
    if target < 0 || target >= list.len() as i32 {
        return false;
    }
    list.swap(index, target as usize);
    true
}

fn editor_parent_size(elements: &[Element], id: &str, skin_size: [f32; 2]) -> [f32; 2] {
    if elements.iter().any(|element| element.id() == id) {
        return skin_size;
    }
    for element in elements {
        let Some(children) = element.children() else {
            continue;
        };
        if find_element(children, id).is_some() {
            let rect = element.rect();
            return editor_parent_size(children, id, [rect[2], rect[3]]);
        }
    }
    skin_size
}

/// Plans a track drag inside the folder-grouped playlist.
///
/// `None` means the folder's tracks are contiguous in the flat queue, so one
/// `move_track(from, to)` is enough. `Some(swaps)` lists flat-position pairs to
/// swap in order (for non-contiguous folder groups, keeping the folder's place
/// in the list stable); an empty list means the drop is a no-op (same index or
/// a track dropped onto another folder's row).
fn group_reorder_swaps(
    folder_keys: &[&str],
    from: usize,
    to: usize,
) -> Option<Vec<(usize, usize)>> {
    if from == to || from >= folder_keys.len() || to >= folder_keys.len() {
        return Some(Vec::new());
    }
    let folder = folder_keys[from];
    if folder_keys[to] != folder {
        return Some(Vec::new());
    }
    let slots: Vec<usize> = folder_keys
        .iter()
        .enumerate()
        .filter(|(_, key)| **key == folder)
        .map(|(index, _)| index)
        .collect();
    if slots.windows(2).all(|pair| pair[1] == pair[0] + 1) {
        return None;
    }
    let from_pos = slots.iter().position(|slot| *slot == from)?;
    let to_pos = slots.iter().position(|slot| *slot == to)?;
    let mut swaps = Vec::new();
    if from_pos < to_pos {
        for k in from_pos..to_pos {
            swaps.push((slots[k], slots[k + 1]));
        }
    } else if from_pos > to_pos {
        for k in (to_pos + 1..=from_pos).rev() {
            swaps.push((slots[k - 1], slots[k]));
        }
    }
    Some(swaps)
}

fn format_time(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes}:{seconds:02}")
}

/// Text of the floating skin-knob value tooltip: seek knobs show `m:ss`
/// clamped to `max_value` milliseconds, other knobs show 0..100 (volume %),
/// mirroring the web `formatControlTooltip`.
fn format_control_tooltip(is_seek: bool, value: f32, max_value: f32) -> String {
    if is_seek {
        let clamped = if max_value > 0.0 {
            value.clamp(0.0, max_value)
        } else {
            value.max(0.0)
        };
        format_time(clamped.round().max(0.0) as u64)
    } else {
        format!("{}", (value * 100.0).round() as i32)
    }
}

fn image_format_for(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 4 && &bytes[..4] == b"GIF8" {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(ImageFormat::Bmp);
    }
    None
}

/// Window-level shortcuts matching the web host's `App.svelte` keydown
/// handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlobalShortcut {
    Quit,
    TogglePlayback,
}

/// Maps a keystroke to a window shortcut. Ctrl+Q (or Win/Cmd+Q) always quits,
/// even while typing; plain Space toggles play/pause unless a text input owns
/// focus (`isTypingTarget` in the web host). Modified Space (Shift+Space,
/// Ctrl+Space, …) stays unbound.
fn global_shortcut_for(
    key: &str,
    modifiers: &Modifiers,
    text_input_focused: bool,
) -> Option<GlobalShortcut> {
    if key == "q" && (modifiers.control || modifiers.platform) {
        return Some(GlobalShortcut::Quit);
    }
    if key == "space" && !modifiers.modified() && !text_input_focused {
        return Some(GlobalShortcut::TogglePlayback);
    }
    None
}

/// Converts GPUI's current window bounds (which keep the restore bounds while
/// maximized/fullscreen) into the persisted geometry.
fn saved_bounds_from_window(bounds: WindowBounds) -> SavedWindowBounds {
    let (inner, maximized) = match bounds {
        WindowBounds::Windowed(inner) => (inner, false),
        WindowBounds::Maximized(inner) | WindowBounds::Fullscreen(inner) => (inner, true),
    };
    SavedWindowBounds {
        x: inner.origin.x.as_f32().round(),
        y: inner.origin.y.as_f32().round(),
        width: inner.size.width.as_f32().round(),
        height: inner.size.height.as_f32().round(),
        maximized,
    }
}

/// Sanitizes persisted geometry and keeps at least part of the window inside
/// the chosen display (`(left, top, right, bottom)` in logical px). Returns
/// `(x, y, width, height)` or `None` when the saved geometry is unusable
/// (non-finite or smaller than the window minimum).
fn restored_window_geometry(
    saved: SavedWindowBounds,
    display: Option<(f32, f32, f32, f32)>,
) -> Option<(f32, f32, f32, f32)> {
    if !saved.x.is_finite()
        || !saved.y.is_finite()
        || !saved.width.is_finite()
        || !saved.height.is_finite()
        || saved.width < MIN_WINDOW_WIDTH
        || saved.height < MIN_WINDOW_HEIGHT
    {
        return None;
    }
    let mut width = saved.width.min(16000.0);
    let mut height = saved.height.min(16000.0);
    let mut x = saved.x;
    let mut y = saved.y;
    if let Some((left, top, right, bottom)) = display {
        let display_width = (right - left).max(1.0);
        let display_height = (bottom - top).max(1.0);
        width = width
            .min(display_width)
            .max(MIN_WINDOW_WIDTH.min(display_width));
        height = height
            .min(display_height)
            .max(MIN_WINDOW_HEIGHT.min(display_height));
        // Keep a titlebar-sized slice horizontally and the titlebar itself
        // reachable on the display.
        let min_visible_x = 120.0_f32.min(width);
        let min_visible_y = 80.0_f32.min(height);
        x = x.clamp(left - width + min_visible_x, right - min_visible_x);
        y = y.clamp(top, bottom - min_visible_y);
    }
    Some((x.round(), y.round(), width.round(), height.round()))
}

fn load_prototype_state(path: &std::path::Path) -> PrototypeState {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<PrototypeState>(&text).ok())
        .unwrap_or_default()
}

/// Startup window bounds: the saved geometry when usable (clamped to the
/// display that contains the saved origin, else the primary display), or the
/// default centered 1180×760 window.
fn restore_window_bounds(saved: Option<SavedWindowBounds>, cx: &App) -> WindowBounds {
    let default = || WindowBounds::centered(None, size(px(1180.), px(760.)), cx);
    let Some(saved) = saved else {
        return default();
    };
    let displays = cx.displays();
    let containing = displays.iter().find(|display| {
        let bounds = display.bounds();
        let left = bounds.origin.x.as_f32();
        let top = bounds.origin.y.as_f32();
        let right = left + bounds.size.width.as_f32();
        let bottom = top + bounds.size.height.as_f32();
        saved.x >= left && saved.x < right && saved.y >= top && saved.y < bottom
    });
    let display = containing.cloned().or_else(|| cx.primary_display());
    let display_rect = display.map(|display| {
        let bounds = display.bounds();
        let left = bounds.origin.x.as_f32();
        let top = bounds.origin.y.as_f32();
        (
            left,
            top,
            left + bounds.size.width.as_f32(),
            top + bounds.size.height.as_f32(),
        )
    });
    let Some((x, y, width, height)) = restored_window_geometry(saved, display_rect) else {
        return default();
    };
    let inner = Bounds {
        origin: point(px(x), px(y)),
        size: size(px(width), px(height)),
    };
    if saved.maximized {
        WindowBounds::Maximized(inner)
    } else {
        WindowBounds::Windowed(inner)
    }
}

/// Pane under the pointer during an OS file drag: the library sidebar wins
/// when rectangles overlap (the sidebar is checked first), otherwise playlist.
fn drop_target_in_rects(
    position: (f32, f32),
    library: Option<(f32, f32, f32, f32)>,
    playlist: Option<(f32, f32, f32, f32)>,
) -> Option<DropPane> {
    let inside = |rect: (f32, f32, f32, f32)| {
        position.0 >= rect.0
            && position.0 < rect.0 + rect.2
            && position.1 >= rect.1
            && position.1 < rect.1 + rect.3
    };
    if library.is_some_and(inside) {
        Some(DropPane::Library)
    } else if playlist.is_some_and(inside) {
        Some(DropPane::Playlist)
    } else {
        None
    }
}

/// (title, description) shown in the OS file-drop overlay, matching the web
/// `App.svelte` drop overlay texts.
fn file_drop_overlay_text(target: Option<DropPane>) -> (&'static str, &'static str) {
    match target {
        Some(DropPane::Library) => (
            "라이브러리에만 추가",
            "라이브러리와 옵션 폴더 목록에 등록하며, 재생목록에는 추가하지 않습니다",
        ),
        Some(DropPane::Playlist) => (
            "재생목록에만 추가",
            "재생목록에만 추가하며, 라이브러리와 옵션 폴더 목록은 바뀌지 않습니다",
        ),
        None => (
            "놓을 위치를 선택하세요",
            "라이브러리 창에 놓으면 라이브러리에만, 재생목록 창에 놓으면 재생목록에만 추가됩니다",
        ),
    }
}

/// Menu label of the enabled `action` plugin providing album-cover lookup
/// (`action == "cover-finder"`), or `None` when no such plugin is enabled.
fn cover_finder_menu_label(plugins: &[PluginInfo]) -> Option<String> {
    plugins
        .iter()
        .find(|plugin| {
            plugin.kind == "action"
                && plugin.action.as_deref() == Some("cover-finder")
                && plugin.enabled
        })
        .map(|plugin| {
            plugin
                .menu_label
                .clone()
                .unwrap_or_else(|| plugin.name.clone())
        })
}

/// Sources handed to the folder watcher: the configured library sources while
/// `watchFolders` is enabled, otherwise none.
fn watch_sources(watch_folders: bool, sources: &[String]) -> Vec<String> {
    if watch_folders {
        sources.to_vec()
    } else {
        Vec::new()
    }
}

/// Host→worker `state` message for visualizer plugins: playback status plus
/// the current track's metadata (or `null`). Sent whenever either changes and
/// delivered to `self.onmessage` / `addEventListener("message", fn)` handlers.
fn visualizer_host_state(playing: bool, track: Option<&Track>) -> serde_json::Value {
    let track = match track {
        Some(track) => serde_json::json!({
            "id": track.id,
            "title": track.title,
            "artist": track.artist,
            "album": track.album,
            "durationMs": track.duration_ms,
        }),
        None => serde_json::Value::Null,
    };
    serde_json::json!({
        "type": "state",
        "playing": playing,
        "track": track,
    })
}

pub fn run(
    core: AppCore,
    settings_root: PathBuf,
    default_dir: PathBuf,
    start_hidden: bool,
    instance_guard: SingleInstanceGuard,
) {
    let portable_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| settings_root.clone());
    let themes_dir = settings_root.join("themes");
    let state_path = settings_root.join("gpui-state.json");
    let app = gpui_kit::application().with_assets(AllAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        let saved_state = load_prototype_state(&state_path);
        let window_options = WindowOptions {
            window_bounds: Some(restore_window_bounds(saved_state.window, cx)),
            window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
            ..TitleBar::window_options()
        };
        let core_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(core)));
        let themes_dir = themes_dir.clone();
        let state_path = state_path.clone();
        let portable_dir = portable_dir.clone();
        let default_dir = default_dir.clone();
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            window.set_window_title("momsory");
            Theme::change(ThemeMode::Dark, Some(window), cx);
            let core = core_slot
                .lock()
                .expect("core slot")
                .take()
                .expect("core is created once");
            cx.new(|cx| {
                MomsoryApp::new(
                    core,
                    window,
                    cx,
                    themes_dir,
                    state_path,
                    portable_dir,
                    default_dir,
                    start_hidden,
                    instance_guard,
                )
            })
        })
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod tests {
    use super::{
        AppearanceScope, AppearanceSettings, EQ_PRESETS, GlobalShortcut, MarketView,
        PlaybackStatus, TRACK_COLOR_PRESETS, absolute_rect_for, appearance_color_key,
        appearance_target, clamp_menu_position, clamped_sidebar_width, collect_element_ids,
        color_token_usage_count, contains_animator, cover_finder_menu_label,
        create_default_element, custom_track_color_luminance, cycle_name, duplicate_element,
        editor_parent_size, element_ancestor_ids, element_color_slot_value, element_color_slots,
        element_type_name, eq_preset_for, explorer_select_arg, find_element, find_element_mut,
        flatten_editor_elements, format_appearance_size, format_control_tooltip, format_gain,
        format_param_value, global_shortcut_for, group_reorder_swaps, layout_for_preset,
        layout_library_on_right, layout_player_full_width, layout_preset_label, move_element_in_z,
        next_color_token_name, non_player_sidebar_on_right, normalize_element_color,
        normalize_hex_input, palette_fallbacks, palette_mono_font, palette_ui_font,
        parse_css_color, remove_element, rename_color_token_refs, rename_element,
        rename_resource_refs, reorder_folder_order, reorder_path_order, replacement_asset_src,
        resource_key_slug, resource_usage_count, scale_skin_preview, selected_root_ids,
        set_element_color_slot, tray_tooltip_text, unique_element_id, unique_resource_key,
        unique_skin_copy_id, unique_skin_copy_name, valid_element_id, valid_skin_asset_path,
        valid_skin_color, visualizer_host_state, watch_sources,
    };
    use skin_core::{Element, Skin as SkinModel};

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn library_folder_reorder_moves_dragged_folder_like_the_playlist() {
        let order = strings(&["a", "b", "c", "d"]);
        assert_eq!(
            reorder_folder_order(&order, "a", "c"),
            Some(strings(&["b", "c", "a", "d"]))
        );
        assert_eq!(
            reorder_folder_order(&order, "d", "b"),
            Some(strings(&["a", "d", "b", "c"]))
        );
        assert_eq!(
            reorder_folder_order(&order, "b", "a"),
            Some(strings(&["b", "a", "c", "d"]))
        );
        assert_eq!(
            reorder_folder_order(&order, "c", "d"),
            Some(strings(&["a", "b", "d", "c"]))
        );
        assert_eq!(
            reorder_folder_order(&order, "B", "A"),
            Some(strings(&["b", "a", "c", "d"]))
        );
        assert_eq!(reorder_folder_order(&order, "a", "a"), None);
        assert_eq!(reorder_folder_order(&order, "a", "zzz"), None);
        assert_eq!(reorder_folder_order(&order, "zzz", "a"), None);
    }

    #[test]
    fn editor_layer_helpers_add_remove_and_reorder_elements() {
        let mut skin = sample_skin();
        assert!(remove_element(&mut skin.elements, "label"));
        assert!(find_element(&skin.elements, "label").is_none());
        assert!(!remove_element(&mut skin.elements, "label"));

        let mut skin = sample_skin();
        let first_id = unique_element_id(&skin.elements, "text");
        assert_eq!(first_id, "text-1");
        let first = create_default_element("Text", first_id.clone(), &skin).expect("text");
        let second = create_default_element("Text", "text-2".to_string(), &skin).expect("text");
        skin.elements.push(first);
        skin.elements.push(second);
        assert_eq!(unique_element_id(&skin.elements, "text"), "text-3");
        let before: Vec<String> = skin
            .elements
            .iter()
            .map(|element| element.id().to_string())
            .collect();
        assert_eq!(before, vec!["bg", "box", "text-1", "text-2"]);
        assert!(move_element_in_z(&mut skin.elements, "text-1", -1));
        let after: Vec<String> = skin
            .elements
            .iter()
            .map(|element| element.id().to_string())
            .collect();
        assert_eq!(after, vec!["bg", "text-1", "box", "text-2"]);
        assert!(!move_element_in_z(&mut skin.elements, "text-1", -5));
        assert!(!move_element_in_z(&mut skin.elements, "missing", 1));

        let sample = sample_skin();
        assert_eq!(
            editor_parent_size(&sample.elements, "label", [200.0, 100.0]),
            [100.0, 50.0]
        );
        assert_eq!(
            editor_parent_size(&sample.elements, "bg", [200.0, 100.0]),
            [200.0, 100.0]
        );
        let image = create_default_element("Image", "image-1".to_string(), &sample).expect("image");
        let rect = image.rect();
        assert!(rect[0] >= 0.0 && rect[1] >= 0.0);
        assert!(rect[0] + rect[2] <= sample.size.width);
        assert!(rect[1] + rect[3] <= sample.size.height);
        // the sample skin has no resources, so a Button cannot be created
        assert!(create_default_element("Button", "button-1".to_string(), &sample).is_none());
        assert!(create_default_element("Unknown", "x".to_string(), &sample).is_none());
        let container =
            create_default_element("Container", "box-2".to_string(), &sample).expect("container");
        assert!(
            container
                .children()
                .is_some_and(|children| children.is_empty())
        );
    }

    #[test]
    fn appearance_size_formatting_and_defaults_match_the_web_runtime() {
        assert_eq!(format_appearance_size(13.0), "13px");
        assert_eq!(format_appearance_size(12.5), "12.5px");
        assert_eq!(format_appearance_size(10.0), "10px");
        assert_eq!(format_appearance_size(22.4), "22.5px");
        assert_eq!(format_appearance_size(9.3), "9.5px");
        let defaults = AppearanceSettings::default();
        assert_eq!(defaults.thumbnail_scale, 100.0);
        assert_eq!(defaults.title_size, 13.0);
        assert_eq!(defaults.track_size, 12.5);
        assert!(parse_css_color("#ffc46b").is_some());
    }

    #[test]
    fn plugin_param_formatting_trims_and_appends_units() {
        assert_eq!(format_param_value(0.5, None), "0.5");
        assert_eq!(format_param_value(1.0, Some("dB")), "1 dB");
        assert_eq!(format_param_value(0.25, Some("dB")), "0.25 dB");
        assert_eq!(format_param_value(0.1234, None), "0.12");
        assert_eq!(format_param_value(2.0, Some("")), "2");
        assert_eq!(format_param_value(-0.6, Some("%")), "-0.6 %");
    }

    fn sample_skin() -> SkinModel {
        serde_json::from_str(
            r#"{
                "formatVersion": 1,
                "id": "sample",
                "name": "Sample",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    { "type": "Image", "id": "bg", "rect": [0, 0, 200, 100] },
                    {
                        "type": "Container",
                        "id": "box",
                        "rect": [10, 20, 100, 50],
                        "children": [
                            { "type": "Text", "id": "label", "rect": [5, 6, 80, 20], "bind": "track.title" }
                        ]
                    }
                ]
            }"#,
        )
        .expect("sample skin")
    }

    #[test]
    fn custom_template_insert_gets_fresh_ids_remapped_tokens_and_centered_rect() {
        let template = app_core::CustomTemplate {
            name: "card".to_string(),
            element: serde_json::json!({
                "type": "Container",
                "id": "card",
                "rect": [0, 0, 120, 60],
                "children": [
                    { "type": "Image", "id": "bg", "rect": [0, 0, 120, 60], "color": "missingColor" },
                    {
                        "type": "Text",
                        "id": "title",
                        "rect": [4, 4, 100, 20],
                        "fallback": "x",
                        "style": { "color": "missingColor", "font": "missingFont" }
                    },
                    {
                        "type": "Text",
                        "id": "keep",
                        "rect": [4, 30, 100, 20],
                        "style": { "color": "panel", "font": "body" }
                    }
                ]
            }),
        };
        let mut skin = sample_skin();
        skin.theme
            .colors
            .insert("panel".to_string(), "#112233".to_string());
        skin.theme
            .fonts
            .insert("body".to_string(), "12px Inter".to_string());
        // Selected container (`box`, 100×50) is smaller than the 120×60
        // template: inserted inside it, scaled to fit and centered, with fresh
        // ids and missing color/font tokens remapped to the draft's tokens.
        let new_id = super::insert_custom_template(&mut skin, &template, Some("box"))
            .expect("insert into selected container");
        assert_eq!(new_id, "card-copy-1");
        let Some(Element::Container(box_element)) = find_element(&skin.elements, "box") else {
            panic!("box container missing");
        };
        assert_eq!(box_element.children.len(), 2);
        let inserted = box_element.children.last().expect("inserted container");
        assert_eq!(inserted.id(), "card-copy-1");
        let Element::Container(card) = inserted else {
            panic!("expected inserted container");
        };
        assert_eq!(card.rect, [0.0, 0.0, 100.0, 50.0]);
        assert_eq!(card.children.len(), 3);
        let mut ids = Vec::new();
        collect_element_ids(&skin.elements, &mut ids);
        let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
        assert_eq!(
            unique.len(),
            ids.len(),
            "duplicate ids after insert: {ids:?}"
        );
        assert_eq!(card.children[0].id(), "bg-copy-1");
        assert!(matches!(
            &card.children[0],
            Element::Image(image) if image.color.as_deref() == Some("panel")
        ));
        assert!(matches!(
            &card.children[1],
            Element::Text(text)
                if text.style.as_ref().is_some_and(|style| {
                    style.color.as_deref() == Some("panel")
                        && style.font.as_deref() == Some("body")
                })
        ));
        // Existing tokens in the draft stay untouched.
        assert!(matches!(
            &card.children[2],
            Element::Text(text)
                if text.style.as_ref().is_some_and(|style| {
                    style.color.as_deref() == Some("panel")
                        && style.font.as_deref() == Some("body")
                })
        ));

        // No selection: inserted in the root list at built size, centered in
        // the 200×100 skin with another fresh id.
        let second_id =
            super::insert_custom_template(&mut skin, &template, None).expect("insert into root");
        assert_eq!(second_id, "card-copy-2");
        let Some(Element::Container(second)) = find_element(&skin.elements, &second_id) else {
            panic!("second template missing");
        };
        assert_eq!(second.rect, [40.0, 20.0, 120.0, 60.0]);

        // A draft without any theme tokens drops missing color/font references.
        let mut plain = sample_skin();
        let plain_id =
            super::insert_custom_template(&mut plain, &template, None).expect("plain insert");
        let Some(Element::Container(card)) = find_element(&plain.elements, &plain_id) else {
            panic!("plain template missing");
        };
        assert!(matches!(
            &card.children[0],
            Element::Image(image) if image.color.is_none()
        ));
        assert!(matches!(
            &card.children[1],
            Element::Text(text)
                if text.style.as_ref().is_some_and(|style| {
                    style.color.is_none() && style.font.is_none()
                })
        ));
    }

    #[test]
    fn move_element_to_container_tracks_targets_clamps_rects_and_keeps_absolute_position() {
        use super::{container_targets, move_element_to_parent, parent_container_id};
        let mut skin = sample_skin();
        let outer: Element = serde_json::from_str(
            r#"{
                "type": "Container",
                "id": "outer",
                "rect": [120, 10, 70, 40],
                "children": [
                    { "type": "Container", "id": "inner", "rect": [2, 2, 20, 10], "children": [] },
                    { "type": "Image", "id": "deco", "rect": [0, 0, 5, 5] }
                ]
            }"#,
        )
        .expect("outer container");
        skin.elements.push(outer);
        // Move targets: every container in draw order with `· ` depth labels,
        // excluding the selected element and its descendants.
        assert_eq!(
            container_targets(&skin.elements, "label"),
            vec![
                ("box".to_string(), "box".to_string()),
                ("outer".to_string(), "outer".to_string()),
                ("inner".to_string(), "· inner".to_string()),
            ]
        );
        assert_eq!(
            container_targets(&skin.elements, "box"),
            vec![
                ("outer".to_string(), "outer".to_string()),
                ("inner".to_string(), "· inner".to_string()),
            ]
        );
        assert_eq!(
            container_targets(&skin.elements, "outer"),
            vec![("box".to_string(), "box".to_string())]
        );
        assert_eq!(
            container_targets(&skin.elements, "inner"),
            vec![
                ("box".to_string(), "box".to_string()),
                ("outer".to_string(), "outer".to_string()),
            ]
        );
        assert_eq!(
            container_targets(&skin.elements, "bg"),
            vec![
                ("box".to_string(), "box".to_string()),
                ("outer".to_string(), "outer".to_string()),
                ("inner".to_string(), "· inner".to_string()),
            ]
        );
        let size = [skin.size.width, skin.size.height];
        let label_abs: [f32; 4] = [15.0, 26.0, 80.0, 20.0];
        assert_eq!(
            super::absolute_rect_for(&skin.elements, "label"),
            Some(label_abs)
        );
        assert_eq!(
            parent_container_id(&skin.elements, "label").as_deref(),
            Some("box")
        );
        // Into `outer` (origin 120,10, 70×40): relative x -105 clamps to 0, the
        // 80 px width shrinks to the 70 px parent, y stays 16 (absolute y 26).
        assert_eq!(
            move_element_to_parent(&mut skin.elements, size, "label", Some("outer")),
            Ok(true)
        );
        assert_eq!(
            parent_container_id(&skin.elements, "label").as_deref(),
            Some("outer")
        );
        assert_eq!(
            super::absolute_rect_for(&skin.elements, "label"),
            Some([120.0, 26.0, 70.0, 20.0])
        );
        let Some(Element::Container(box_element)) = find_element(&skin.elements, "box") else {
            panic!("box missing");
        };
        assert!(box_element.children.is_empty());
        let Some(Element::Container(outer_element)) = find_element(&skin.elements, "outer") else {
            panic!("outer missing");
        };
        assert_eq!(
            outer_element.children.last().map(|item| item.id()),
            Some("label")
        );
        // Same parent again is a no-op.
        assert_eq!(
            move_element_to_parent(&mut skin.elements, size, "label", Some("outer")),
            Ok(false)
        );
        // Back to the root: absolute rect fits in the 200×100 skin and is kept.
        assert_eq!(
            move_element_to_parent(&mut skin.elements, size, "label", None),
            Ok(true)
        );
        assert_eq!(parent_container_id(&skin.elements, "label"), None);
        assert_eq!(
            super::absolute_rect_for(&skin.elements, "label"),
            Some([120.0, 26.0, 70.0, 20.0])
        );
        assert_eq!(skin.elements.last().map(|item| item.id()), Some("label"));
        assert_eq!(
            move_element_to_parent(&mut skin.elements, size, "label", None),
            Ok(false)
        );
        // Invalid targets are rejected without touching the tree.
        assert!(
            move_element_to_parent(&mut skin.elements, size, "label", Some("missing")).is_err()
        );
        assert!(move_element_to_parent(&mut skin.elements, size, "label", Some("bg")).is_err());
        assert!(move_element_to_parent(&mut skin.elements, size, "box", Some("box")).is_err());
        assert!(move_element_to_parent(&mut skin.elements, size, "outer", Some("inner")).is_err());
        assert!(move_element_to_parent(&mut skin.elements, size, "box", Some("label")).is_err());
        assert!(move_element_to_parent(&mut skin.elements, size, "label", Some("label")).is_err());
        // A moved container that is larger than the new parent shrinks and
        // re-clamps its descendants into its new bounds.
        let mut small: SkinModel = serde_json::from_str(
            r#"{
                "formatVersion": 1,
                "id": "small",
                "name": "Small",
                "size": { "width": 300, "height": 120 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    { "type": "Container", "id": "tiny", "rect": [150, 0, 120, 60], "children": [] },
                    {
                        "type": "Container",
                        "id": "wide",
                        "rect": [0, 0, 200, 100],
                        "children": [
                            { "type": "Image", "id": "far", "rect": [180, 90, 15, 8] }
                        ]
                    }
                ]
            }"#,
        )
        .expect("small skin");
        assert_eq!(
            move_element_to_parent(&mut small.elements, [300.0, 120.0], "wide", Some("tiny")),
            Ok(true)
        );
        let Some(Element::Container(tiny)) = find_element(&small.elements, "tiny") else {
            panic!("tiny missing");
        };
        assert_eq!(tiny.children.len(), 1);
        assert_eq!(tiny.children[0].id(), "wide");
        assert_eq!(tiny.children[0].rect(), [0.0, 0.0, 120.0, 60.0]);
        let Element::Container(wide) = &tiny.children[0] else {
            panic!("wide must stay a container");
        };
        assert_eq!(wide.children[0].rect(), [105.0, 52.0, 15.0, 8.0]);
    }

    #[test]
    fn skin_meta_values_dimensions_and_size_resize_follow_web_rules() {
        use super::{
            next_skin_dimension, optional_meta_value, resize_skin_draft, set_element_anchor,
            toggle_anchor_edge,
        };
        use skin_core::AnchorEdge;
        // Author/description: trimmed, empty clears to None.
        assert_eq!(optional_meta_value(""), None);
        assert_eq!(optional_meta_value("   "), None);
        assert_eq!(
            optional_meta_value("  Momsory  "),
            Some("Momsory".to_string())
        );
        // Authored skin dimensions: width 120–4000, height 60–4000, rounded.
        assert_eq!(next_skin_dimension(768.0, 0, 10.0), 778.0);
        assert_eq!(next_skin_dimension(120.0, 0, -10.0), 120.0);
        assert_eq!(next_skin_dimension(4000.0, 0, 10.0), 4000.0);
        assert_eq!(next_skin_dimension(60.0, 1, -10.0), 60.0);
        assert_eq!(next_skin_dimension(281.0, 1, 10.0), 291.0);
        assert_eq!(next_skin_dimension(120.4, 0, 0.0), 120.0);
        // Skin size changes re-flow top-level elements by anchors, then clamp.
        let mut skin = sample_skin();
        let next_anchor = toggle_anchor_edge(skin.elements[0].anchor(), AnchorEdge::Right);
        set_element_anchor(&mut skin.elements[0], next_anchor);
        resize_skin_draft(&mut skin.elements, (200.0, 100.0), (400.0, 150.0));
        assert_eq!(skin.elements[0].rect(), [0.0, 0.0, 400.0, 100.0]);
        assert_eq!(skin.elements[1].rect(), [10.0, 20.0, 100.0, 50.0]);
        resize_skin_draft(&mut skin.elements, (400.0, 150.0), (120.0, 60.0));
        assert_eq!(skin.elements[0].rect(), [0.0, 0.0, 120.0, 60.0]);
        assert_eq!(skin.elements[1].rect(), [10.0, 10.0, 100.0, 50.0]);
    }

    #[test]
    fn anchors_toggle_normalize_summary_and_responsive_skin_size_match_web() {
        use super::{
            anchor_ordered_edges, anchor_summary, normalize_anchor, responsive_skin_size,
            set_element_anchor, toggle_anchor_edge,
        };
        use skin_core::{Anchor, AnchorEdge};
        let default = Anchor::default();
        assert_eq!(
            anchor_ordered_edges(&default),
            vec![AnchorEdge::Left, AnchorEdge::Top]
        );
        assert_eq!(anchor_summary(&default), "왼쪽 고정 · 위 고정");
        let right = toggle_anchor_edge(&default, AnchorEdge::Right);
        assert_eq!(
            anchor_ordered_edges(&right),
            vec![AnchorEdge::Left, AnchorEdge::Top, AnchorEdge::Right]
        );
        assert_eq!(anchor_summary(&right), "가로 늘이기 · 위 고정");
        let stretched = toggle_anchor_edge(&right, AnchorEdge::Bottom);
        assert_eq!(anchor_summary(&stretched), "가로 늘이기 · 세로 늘이기");
        let centered = toggle_anchor_edge(
            &toggle_anchor_edge(&stretched, AnchorEdge::Left),
            AnchorEdge::Right,
        );
        assert_eq!(
            anchor_ordered_edges(&centered),
            vec![AnchorEdge::Top, AnchorEdge::Bottom]
        );
        assert_eq!(anchor_summary(&centered), "가로 가운데 · 세로 늘이기");
        let none = toggle_anchor_edge(
            &toggle_anchor_edge(&centered, AnchorEdge::Top),
            AnchorEdge::Bottom,
        );
        assert!(anchor_ordered_edges(&none).is_empty());
        assert!(!none.is_default());
        assert_eq!(anchor_summary(&none), "가로 가운데 · 세로 가운데");
        let right_bottom =
            normalize_anchor(&[AnchorEdge::Bottom, AnchorEdge::Right, AnchorEdge::Right]);
        assert_eq!(
            anchor_ordered_edges(&right_bottom),
            vec![AnchorEdge::Right, AnchorEdge::Bottom]
        );
        assert_eq!(anchor_summary(&right_bottom), "오른쪽 고정 · 아래 고정");
        let back = toggle_anchor_edge(&right, AnchorEdge::Right);
        assert_eq!(back, Anchor::default());
        assert!(back.is_default());
        // set_element_anchor writes the anchor on every element variant.
        let mut skin = sample_skin();
        set_element_anchor(&mut skin.elements[0], right.clone());
        assert_eq!(skin.elements[0].anchor(), &right);
        set_element_anchor(&mut skin.elements[1], back.clone());
        assert_eq!(skin.elements[1].anchor(), &default);
        // Responsive skin sizing (web SkinRenderer): responsive skins stretch
        // width to the stage (never below authored width) and keep height;
        // fixed skins keep their authored size.
        let skin = sample_skin();
        assert!(skin.responsive);
        assert_eq!(responsive_skin_size(&skin, 600.0), [600.0, 100.0]);
        assert_eq!(responsive_skin_size(&skin, 120.0), [200.0, 100.0]);
        let mut fixed = skin.clone();
        fixed.responsive = false;
        assert_eq!(responsive_skin_size(&fixed, 600.0), [200.0, 100.0]);
        assert_eq!(responsive_skin_size(&fixed, 120.0), [200.0, 100.0]);
    }

    #[test]
    fn container_drop_target_prefers_deepest_smallest_and_skips_current_parent_or_own_subtree() {
        use super::find_container_drop_target;
        let mut skin = sample_skin();
        let outer: Element = serde_json::from_str(
            r#"{
                "type": "Container",
                "id": "outer",
                "rect": [120, 10, 70, 40],
                "children": [
                    { "type": "Container", "id": "inner", "rect": [2, 2, 20, 10], "children": [] },
                    { "type": "Image", "id": "deco", "rect": [0, 0, 5, 5] }
                ]
            }"#,
        )
        .expect("outer container");
        skin.elements.push(outer);
        let elements = &skin.elements;
        // Selected `label` lives in `box` (abs 10..110 × 20..70).
        assert_eq!(
            find_container_drop_target(elements, "label", 170.0, 40.0),
            Some("outer".to_string())
        );
        // Inside `outer` and its child `inner` (depth 1) -> deepest wins.
        assert_eq!(
            find_container_drop_target(elements, "label", 130.0, 17.0),
            Some("inner".to_string())
        );
        // Over its current parent (box) or empty root space -> no reparent.
        assert_eq!(
            find_container_drop_target(elements, "label", 50.0, 40.0),
            None
        );
        assert_eq!(
            find_container_drop_target(elements, "label", 5.0, 5.0),
            None
        );
        // The dragged container's own subtree never counts as a target.
        assert_eq!(
            find_container_drop_target(elements, "box", 50.0, 40.0),
            None
        );
        assert_eq!(
            find_container_drop_target(elements, "box", 170.0, 40.0),
            Some("outer".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "box", 130.0, 17.0),
            Some("inner".to_string())
        );
        // Dragging `outer`: its own rect (including `inner`) is excluded.
        assert_eq!(
            find_container_drop_target(elements, "outer", 130.0, 17.0),
            None
        );
        assert_eq!(
            find_container_drop_target(elements, "outer", 50.0, 40.0),
            Some("box".to_string())
        );
        // Dragging `inner`: the best hit is its current parent `outer` -> None.
        assert_eq!(
            find_container_drop_target(elements, "inner", 130.0, 17.0),
            None
        );
        assert_eq!(
            find_container_drop_target(elements, "inner", 50.0, 40.0),
            Some("box".to_string())
        );
        // Root element: any container under the pointer is a target.
        assert_eq!(
            find_container_drop_target(elements, "bg", 50.0, 40.0),
            Some("box".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "bg", 130.0, 17.0),
            Some("inner".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "bg", 170.0, 40.0),
            Some("outer".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "missing", 1.0, 1.0),
            None
        );
        // Same-depth overlapping containers: the smaller area wins; deeper
        // containers always beat shallower ones.
        let overlap: SkinModel = serde_json::from_str(
            r#"{
                "formatVersion": 1,
                "id": "overlap",
                "name": "Overlap",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    { "type": "Image", "id": "root-img", "rect": [0, 0, 10, 10] },
                    {
                        "type": "Container",
                        "id": "big",
                        "rect": [0, 0, 100, 100],
                        "children": [
                            { "type": "Container", "id": "deep", "rect": [50, 50, 20, 20], "children": [] }
                        ]
                    },
                    { "type": "Container", "id": "other", "rect": [0, 0, 60, 60], "children": [] }
                ]
            }"#,
        )
        .expect("overlap skin");
        let elements = &overlap.elements;
        assert_eq!(
            find_container_drop_target(elements, "root-img", 55.0, 55.0),
            Some("deep".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "root-img", 10.0, 10.0),
            Some("other".to_string())
        );
        assert_eq!(
            find_container_drop_target(elements, "root-img", 80.0, 10.0),
            Some("big".to_string())
        );
    }

    #[test]
    fn editor_skin_load_targets_and_cycle_index_follow_tauri() {
        use super::{editor_skin_cycle_index, editor_skin_target};
        let skins = vec![
            ("default".to_string(), true),
            ("odyssey".to_string(), true),
            ("my-skin".to_string(), false),
        ];
        // Modern (default) maps to the hidden `modern` template copied as editable draft.
        assert_eq!(
            editor_skin_target("default", &skins),
            ("modern".to_string(), true)
        );
        // Embedded built-ins open as copies; user skins open in place; unknown ids are passed through.
        assert_eq!(
            editor_skin_target("odyssey", &skins),
            ("odyssey".to_string(), true)
        );
        assert_eq!(
            editor_skin_target("my-skin", &skins),
            ("my-skin".to_string(), false)
        );
        assert_eq!(
            editor_skin_target("unknown", &skins),
            ("unknown".to_string(), false)
        );
        // Cycle row highlights the draft's listed skin, or Modern for modern* copies.
        assert_eq!(editor_skin_cycle_index("default", &skins), 0);
        assert_eq!(editor_skin_cycle_index("odyssey", &skins), 1);
        assert_eq!(editor_skin_cycle_index("my-skin", &skins), 2);
        assert_eq!(editor_skin_cycle_index("modern-copy", &skins), 0);
        assert_eq!(editor_skin_cycle_index("modern-copy-2", &skins), 0);
        assert_eq!(editor_skin_cycle_index("odyssey-copy", &skins), 1);
        assert_eq!(editor_skin_cycle_index("odyssey-copy-2", &skins), 1);
        assert_eq!(editor_skin_cycle_index("my-skin-copy", &skins), 2);
        assert_eq!(editor_skin_cycle_index("other-copy", &skins), 0);
        assert_eq!(editor_skin_cycle_index("odyssey-copy-x", &skins), 0);
        assert_eq!(editor_skin_cycle_index("mod", &[]), 0);
    }

    #[test]
    fn editor_copy_ids_and_names_stay_unique() {
        let ids = vec!["modern-copy".to_string()];
        assert_eq!(unique_skin_copy_id("modern", &[]), "modern-copy");
        assert_eq!(unique_skin_copy_id("modern", &ids), "modern-copy-2");
        assert_eq!(unique_skin_copy_id("modern-copy", &ids), "modern-copy-copy");
        let ids = vec!["modern-copy".to_string(), "modern-copy-copy".to_string()];
        assert_eq!(
            unique_skin_copy_id("modern-copy", &ids),
            "modern-copy-copy-2"
        );
        assert_eq!(unique_skin_copy_id("", &[]), "custom-skin-copy");
        let names = vec!["Modern 복사본".to_string()];
        assert_eq!(unique_skin_copy_name("Modern", &[]), "Modern 복사본");
        assert_eq!(unique_skin_copy_name("Modern", &names), "Modern 복사본 2");
        assert_eq!(
            unique_skin_copy_name("Modern 복사본", &names),
            "Modern 복사본 복사본"
        );
    }

    #[test]
    fn editor_cycles_names_both_directions() {
        let names = ["a", "b", "c"];
        assert_eq!(cycle_name(&names, Some("a"), 1, None), Some("b"));
        assert_eq!(cycle_name(&names, Some("c"), 1, None), Some("a"));
        assert_eq!(cycle_name(&names, Some("a"), -1, None), Some("c"));
        assert_eq!(cycle_name(&names, Some("missing"), 1, None), Some("a"));
        assert_eq!(cycle_name(&names, Some("missing"), -1, None), Some("c"));
        assert_eq!(cycle_name(&names, None, 1, None), Some("a"));
        let empty: [&str; 0] = [];
        assert_eq!(cycle_name(&empty, Some("a"), 1, None), None);
    }

    #[test]
    fn group_reorder_swaps_only_rewrites_non_contiguous_groups() {
        // contiguous folders: a single move_track is enough
        let keys = ["F", "F", "M", "M"];
        assert_eq!(group_reorder_swaps(&keys, 0, 1), None);
        assert_eq!(group_reorder_swaps(&keys, 1, 0), None);
        // cross-folder drops and no-ops are ignored
        assert_eq!(group_reorder_swaps(&keys, 0, 2), Some(vec![]));
        assert_eq!(group_reorder_swaps(&keys, 1, 1), Some(vec![]));
        assert_eq!(group_reorder_swaps(&keys, 0, 9), Some(vec![]));
        // non-contiguous folder ("A" at 0, 2, 4): swaps keep the slots fixed
        let keys = ["A", "M", "A", "N", "A"];
        assert_eq!(group_reorder_swaps(&keys, 0, 2), Some(vec![(0, 2)]));
        assert_eq!(group_reorder_swaps(&keys, 0, 4), Some(vec![(0, 2), (2, 4)]));
        assert_eq!(group_reorder_swaps(&keys, 4, 0), Some(vec![(2, 4), (0, 2)]));
        assert_eq!(group_reorder_swaps(&keys, 2, 2), Some(vec![]));
        assert_eq!(group_reorder_swaps(&keys, 0, 3), Some(vec![]));
        // simulate the swaps for move 4 -> 0 on items [a0, a1, a2]
        let mut items = ["a0", "a1", "a2"];
        for (p, q) in group_reorder_swaps(&keys, 4, 0).unwrap() {
            let i = p / 2;
            let j = q / 2;
            items.swap(i, j);
        }
        assert_eq!(items, ["a2", "a0", "a1"]);
    }

    #[test]
    fn animator_detection_walks_nested_elements() {
        let skin = sample_skin();
        assert!(!contains_animator(&skin.elements));
        let nested: SkinModel = serde_json::from_str(
            r#"{
                "formatVersion": 1,
                "id": "animated",
                "name": "Animated",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    {
                        "type": "Container",
                        "id": "box",
                        "rect": [0, 0, 200, 100],
                        "children": [
                            {
                                "type": "Animator",
                                "id": "spin",
                                "rect": [10, 10, 32, 32],
                                "resource": "spin",
                                "frames": 8,
                                "fps": 12,
                                "playWhen": "player.playing"
                            }
                        ]
                    }
                ]
            }"#,
        )
        .expect("animated skin");
        assert!(contains_animator(&nested.elements));
    }

    #[test]
    fn eq_gain_formatting_and_preset_matching_follow_the_web_runtime() {
        assert_eq!(format_gain(0.0), "0");
        assert_eq!(format_gain(5.0), "+5");
        assert_eq!(format_gain(-2.0), "-2");
        assert_eq!(format_gain(0.5), "+0.5");
        assert_eq!(format_gain(-3.5), "-3.5");
        assert_eq!(format_gain(1.24), "+1.2");
        assert_eq!(format_gain(1.26), "+1.3");
        assert_eq!(eq_preset_for(&EQ_PRESETS[0].2), Some("flat"));
        assert_eq!(eq_preset_for(&EQ_PRESETS[1].2), Some("rock"));
        assert_eq!(eq_preset_for(&EQ_PRESETS[5].2), Some("bass"));
        let mut custom = EQ_PRESETS[1].2;
        custom[3] = 4.0;
        assert_eq!(eq_preset_for(&custom), None);
        // values within half a step still match the preset
        let mut near = EQ_PRESETS[2].2;
        near[0] += 0.25;
        assert_eq!(eq_preset_for(&near), Some("pop"));
    }

    #[test]
    fn control_tooltip_formatting_matches_the_web_knob_labels() {
        // Volume-style 0..1 knobs show 0..100 rounded like the web SkinKnob.
        assert_eq!(format_control_tooltip(false, 0.0, 1.0), "0");
        assert_eq!(format_control_tooltip(false, 0.704, 1.0), "70");
        assert_eq!(format_control_tooltip(false, 0.705, 1.0), "71");
        assert_eq!(format_control_tooltip(false, 1.0, 1.0), "100");
        // Seek knobs show m:ss clamped to the duration in ms.
        assert_eq!(format_control_tooltip(true, 0.0, 180_000.0), "0:00");
        assert_eq!(format_control_tooltip(true, 83_400.0, 180_000.0), "1:23");
        assert_eq!(format_control_tooltip(true, 999_999.0, 180_000.0), "3:00");
        assert_eq!(format_control_tooltip(true, 5_000.0, 0.0), "0:05");
        assert_eq!(format_control_tooltip(true, -50.0, 0.0), "0:00");
    }

    #[test]
    fn editor_finds_nested_elements_with_absolute_rects() {
        let mut skin = sample_skin();
        let label = find_element(&skin.elements, "label").expect("label");
        assert_eq!(element_type_name(label), "Text");
        assert_eq!(find_element(&skin.elements, "missing"), None);
        assert_eq!(
            absolute_rect_for(&skin.elements, "label"),
            Some([15.0, 26.0, 80.0, 20.0])
        );
        assert_eq!(
            absolute_rect_for(&skin.elements, "box"),
            Some([10.0, 20.0, 100.0, 50.0])
        );
        match find_element_mut(&mut skin.elements, "label") {
            Some(Element::Text(text)) => {
                text.style = Some(skin_core::TextStyle {
                    color: Some("accent".to_string()),
                    ..Default::default()
                });
            }
            _ => panic!("nested text not found"),
        }
        let layers = flatten_editor_elements(&skin.elements);
        assert_eq!(
            layers,
            vec![
                (0, "Image", "bg".to_string()),
                (0, "Container", "box".to_string()),
                (1, "Text", "label".to_string()),
            ]
        );
    }
    #[test]
    fn editor_duplicate_and_rename_helpers() {
        let mut skin = sample_skin();
        assert!(!valid_element_id(""));
        assert!(!valid_element_id("Bad"));
        assert!(!valid_element_id("-lead"));
        assert!(!valid_element_id("trail-"));
        assert!(!valid_element_id("double--dash"));
        assert!(valid_element_id("a"));
        assert!(valid_element_id("label-copy-1"));

        // top-level duplicate: fresh id, +8/+8 offset clamped in the skin,
        // inserted right after the original.
        let new_id = duplicate_element(&mut skin.elements, "bg", [200.0, 100.0]).expect("dup bg");
        assert_eq!(new_id, "bg-copy-1");
        // a full-size element cannot move, so the offset clamps back to 0/0
        assert_eq!(
            find_element(&skin.elements, "bg-copy-1").unwrap().rect(),
            [0.0, 0.0, 200.0, 100.0]
        );
        assert_eq!(skin.elements[0].id(), "bg");
        assert_eq!(skin.elements[1].id(), "bg-copy-1");
        let again = duplicate_element(&mut skin.elements, "bg", [200.0, 100.0]).expect("dup 2");
        assert_eq!(again, "bg-copy-2");

        // nested duplicate: same parent, after the original; a second copy gets
        // a fresh suffix instead of colliding.
        let label =
            duplicate_element(&mut skin.elements, "label", [100.0, 50.0]).expect("dup label");
        assert_eq!(label, "label-copy-1");
        assert_eq!(
            find_element(&skin.elements, "label-copy-1").unwrap().rect(),
            [13.0, 14.0, 80.0, 20.0]
        );
        assert_eq!(
            absolute_rect_for(&skin.elements, "label-copy-1"),
            Some([23.0, 34.0, 80.0, 20.0])
        );
        let container_children = find_element(&skin.elements, "box")
            .unwrap()
            .children()
            .unwrap();
        assert_eq!(
            container_children
                .iter()
                .map(|e| e.id())
                .collect::<Vec<_>>(),
            vec!["label", "label-copy-1"]
        );

        // container duplicate: whole subtree cloned with fresh ids everywhere.
        let box_copy =
            duplicate_element(&mut skin.elements, "box", [200.0, 100.0]).expect("dup box");
        assert_eq!(box_copy, "box-copy-1");
        let copied = find_element(&skin.elements, "box-copy-1").unwrap();
        let copied_children = copied.children().unwrap();
        assert_eq!(copied_children.len(), 2);
        assert_eq!(copied_children[0].id(), "label-copy-2");
        assert_eq!(copied_children[1].id(), "label-copy-1-copy-1");
        assert!(skin.elements.iter().any(|e| e.id() == "box"));
        assert_eq!(
            duplicate_element(&mut skin.elements, "missing", [200.0, 100.0]),
            None
        );

        // rename: valid + unique only; old id disappears, new id resolves.
        assert!(!rename_element(&mut skin.elements, "label", "bg"));
        assert!(!rename_element(&mut skin.elements, "label", "Bad Id"));
        assert!(!rename_element(&mut skin.elements, "missing", "fresh-id"));
        assert!(rename_element(&mut skin.elements, "label", "track-title"));
        assert!(find_element(&skin.elements, "label").is_none());
        assert_eq!(
            absolute_rect_for(&skin.elements, "track-title"),
            Some([15.0, 26.0, 80.0, 20.0])
        );
        assert!(
            flatten_editor_elements(&skin.elements)
                .iter()
                .any(|(_, _, id)| id == "track-title")
        );
    }

    #[test]
    fn editor_preview_scaling_and_asset_src_helpers() {
        assert_eq!(replacement_asset_src("cover.svg", "png"), "cover.png");
        assert_eq!(
            replacement_asset_src("assets/bg.svg", ".JPG"),
            "assets/bg.jpg"
        );
        assert_eq!(
            replacement_asset_src("deep/nested/art.webp", "gif"),
            "deep/nested/art.gif"
        );
        assert_eq!(replacement_asset_src("", "png"), "asset.png");

        let mut skin = sample_skin();
        skin.theme.fonts.insert(
            "title".to_string(),
            "700 22px 'Segoe UI', sans-serif".to_string(),
        );
        if let Some(Element::Text(text)) = find_element_mut(&mut skin.elements, "label") {
            let style = text.style.get_or_insert_with(Default::default);
            style.font = Some("title".to_string());
        }
        if let Some(Element::Container(container)) = find_element_mut(&mut skin.elements, "box") {
            container.radius = Some(8.0);
        }
        let preview = scale_skin_preview(&skin, 0.5);
        assert_eq!(preview.size.width, 100.0);
        assert_eq!(preview.size.height, 50.0);
        assert_eq!(preview.elements[0].rect(), [0.0, 0.0, 100.0, 50.0]);
        let box_preview = &preview.elements[1];
        assert_eq!(box_preview.rect(), [5.0, 10.0, 50.0, 25.0]);
        match box_preview {
            Element::Container(container) => {
                assert_eq!(container.radius, Some(4.0));
                assert_eq!(container.children[0].rect(), [2.5, 3.0, 40.0, 10.0]);
                match &container.children[0] {
                    Element::Text(text) => {
                        let style = text.style.as_ref().expect("style");
                        assert_eq!(style.font_size, Some(11.0));
                    }
                    other => panic!("unexpected child {other:?}"),
                }
            }
            other => panic!("unexpected box {other:?}"),
        }
        // the original draft is untouched
        assert_eq!(skin.size.width, 200.0);
        assert_eq!(
            find_element(&skin.elements, "label").unwrap().rect(),
            [5.0, 6.0, 80.0, 20.0]
        );

        // explicit font sizes override token sizes before scaling
        if let Some(Element::Text(text)) = find_element_mut(&mut skin.elements, "label") {
            text.style.as_mut().unwrap().font_size = Some(30.0);
        }
        let preview = scale_skin_preview(&skin, 2.0);
        match &preview.elements[1] {
            Element::Container(container) => match &container.children[0] {
                Element::Text(text) => {
                    assert_eq!(text.style.as_ref().unwrap().font_size, Some(60.0));
                }
                other => panic!("unexpected child {other:?}"),
            },
            other => panic!("unexpected box {other:?}"),
        }
    }
    #[test]
    fn track_menu_helpers_clamp_format_and_presets() {
        assert_eq!(
            clamp_menu_position(100.0, 120.0, 284.0, 280.0, 1196.0, 768.0),
            (100.0, 120.0)
        );
        assert_eq!(
            clamp_menu_position(1150.0, 740.0, 284.0, 280.0, 1196.0, 768.0),
            (904.0, 480.0)
        );
        assert_eq!(
            clamp_menu_position(0.0, 0.0, 284.0, 280.0, 1196.0, 768.0),
            (8.0, 8.0)
        );
        assert_eq!(
            clamp_menu_position(50.0, 50.0, 284.0, 280.0, 200.0, 200.0),
            (8.0, 8.0)
        );
        assert_eq!(
            explorer_select_arg(r"C:\Music\My Song.wav"),
            "/select,\"C:\\Music\\My Song.wav\""
        );
        assert_eq!(
            explorer_select_arg("C:\\a\"b.wav"),
            "/select,\"C:\\ab.wav\""
        );
        assert_eq!(TRACK_COLOR_PRESETS.len(), 8);
        for (name, hex) in TRACK_COLOR_PRESETS {
            assert!(!name.is_empty());
            assert!(hex.starts_with('#') && hex.len() == 7, "preset {hex}");
            assert!(parse_css_color(hex).is_some(), "preset {hex}");
            let lum = custom_track_color_luminance(hex).expect("luminance");
            assert!(lum < 0.42, "preset {hex} is dark enough for light ink");
        }
        assert!(custom_track_color_luminance("#ffd966").unwrap() > 0.42);
        assert_eq!(custom_track_color_luminance("red"), None);
        assert_eq!(custom_track_color_luminance("#12345"), None);
        assert_eq!(custom_track_color_luminance("#zzzzzz"), None);
    }
    #[test]
    fn appearance_custom_color_helpers_normalize_and_map_keys() {
        assert_eq!(normalize_hex_input("#A1B2C3"), Some("#a1b2c3".to_string()));
        assert_eq!(normalize_hex_input("ffd966"), Some("#ffd966".to_string()));
        assert_eq!(normalize_hex_input(" #abc "), Some("#aabbcc".to_string()));
        assert_eq!(normalize_hex_input(""), None);
        assert_eq!(normalize_hex_input("#12"), None);
        assert_eq!(normalize_hex_input("#12345"), None);
        assert_eq!(normalize_hex_input("#gggggg"), None);
        assert_eq!(normalize_hex_input("red"), None);
        assert_eq!(
            appearance_color_key(AppearanceScope::Library, true),
            "library-title"
        );
        assert_eq!(
            appearance_color_key(AppearanceScope::Playlist, false),
            "playlist-track"
        );
        assert_eq!(
            appearance_target("library-track"),
            Some((AppearanceScope::Library, false))
        );
        assert_eq!(
            appearance_target("playlist-title"),
            Some((AppearanceScope::Playlist, true))
        );
        assert_eq!(appearance_target("other"), None);
        for key in [
            "library-title",
            "library-track",
            "playlist-title",
            "playlist-track",
        ] {
            let (scope, is_title) = appearance_target(key).expect("target");
            assert_eq!(appearance_color_key(scope, is_title), key);
        }
    }
    #[test]
    fn reorder_path_order_moves_dragged_to_target_slot() {
        let order = strings(&["A", "B", "C", "D"]);
        assert_eq!(
            reorder_path_order(&order, "A", "C"),
            Some(strings(&["B", "C", "A", "D"]))
        );
        assert_eq!(
            reorder_path_order(&order, "D", "B"),
            Some(strings(&["A", "D", "B", "C"]))
        );
        assert_eq!(
            reorder_path_order(&order, "B", "A"),
            Some(strings(&["B", "A", "C", "D"]))
        );
        assert_eq!(
            reorder_path_order(&order, "c", "b"),
            Some(strings(&["A", "C", "B", "D"]))
        );
        assert_eq!(reorder_path_order(&order, "A", "A"), None);
        assert_eq!(reorder_path_order(&order, "A", "Z"), None);
        assert_eq!(reorder_path_order(&order, "Z", "A"), None);
    }
    #[test]
    fn skin_theme_color_helpers_validate_and_count_usage() {
        assert!(valid_skin_color("#abc"));
        assert!(valid_skin_color("#A1B2C3"));
        assert!(valid_skin_color("#11223344"));
        assert!(valid_skin_color("rgb(255, 0, 128)"));
        assert!(valid_skin_color("rgba(10, 20, 30, 0.5)"));
        assert!(!valid_skin_color(""));
        assert!(!valid_skin_color("red"));
        assert!(!valid_skin_color("#12"));
        assert!(!valid_skin_color("rgb(nope)"));

        let skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1,
                "id": "usage-sample",
                "name": "Usage Sample",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": { "accent": "#ff8800", "hot": "#112233" }, "fonts": {} },
                "elements": [
                    { "type": "Image", "id": "img", "rect": [0, 0, 20, 20], "color": "accent", "colorPlaying": "accent", "colorPaused": "hot" },
                    {
                        "type": "Container", "id": "box", "rect": [0, 0, 200, 100],
                        "children": [
                            { "type": "Text", "id": "t", "rect": [0, 0, 50, 20], "style": { "color": "accent" } },
                            { "type": "Text", "id": "literal", "rect": [0, 20, 50, 20], "style": { "color": "#ffffff" } },
                            { "type": "Slider", "id": "s", "rect": [0, 40, 80, 12], "bind": "player.volume", "action": "player.setVolume", "style": { "trackColor": "accent", "fillColor": "hot", "thumbColor": "#fff" } },
                            { "type": "Spectrum", "id": "sp", "rect": [0, 50, 80, 20], "style": { "lowColor": "accent", "highColor": "hot" } }
                        ]
                    },
                    { "type": "VuMeter", "id": "vu", "rect": [0, 70, 80, 10], "style": { "lowColor": "accent", "midColor": "hot", "highColor": "accent", "offColor": "off", "peakColor": "accent" } }
                ]
            }"##,
        )
        .expect("usage skin");
        // img color + colorPlaying (2), text (1), slider track (1),
        // spectrum low (1), VU low + high + peak (3)
        assert_eq!(color_token_usage_count(&skin.elements, "accent"), 8);
        // img colorPaused (1), slider fill (1), spectrum high (1), VU mid (1)
        assert_eq!(color_token_usage_count(&skin.elements, "hot"), 4);
        assert_eq!(color_token_usage_count(&skin.elements, "off"), 1);
        assert_eq!(color_token_usage_count(&skin.elements, "unused"), 0);
        // Raw string equality is used: token names are kebab-case, so literal
        // colors never collide with a token name.
        assert_eq!(color_token_usage_count(&skin.elements, "#fff"), 1);
        assert_eq!(color_token_usage_count(&skin.elements, "#ffffff"), 1);
    }
    #[test]
    fn skin_resource_helpers_slug_count_and_uniqueness() {
        assert_eq!(resource_key_slug("My Logo 2"), "my-logo-2");
        assert_eq!(resource_key_slug("  --Weird__Name!! "), "weird-name");
        assert_eq!(resource_key_slug("로고"), "resource");
        assert_eq!(resource_key_slug(""), "resource");
        let mut resources = std::collections::BTreeMap::new();
        resources.insert(
            "logo".to_string(),
            skin_core::Resource {
                src: "assets/logo.png".to_string(),
            },
        );
        resources.insert(
            "logo-2".to_string(),
            skin_core::Resource {
                src: "assets/logo-2.png".to_string(),
            },
        );
        assert_eq!(unique_resource_key(&resources, "logo"), "logo-3");
        assert_eq!(unique_resource_key(&resources, "fresh"), "fresh");

        let skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1,
                "id": "res-sample",
                "name": "Res Sample",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": {}, "fonts": {} },
                "resources": {
                    "logo": { "src": "assets/logo.png" },
                    "btn": { "src": "assets/btn.svg" },
                    "btn-hover": { "src": "assets/btn-hover.svg" },
                    "track": { "src": "assets/track.svg" },
                    "strip": { "src": "assets/strip.png" }
                },
                "elements": [
                    { "type": "Image", "id": "img", "rect": [0, 0, 20, 20], "resource": "logo" },
                    {
                        "type": "Button", "id": "b", "rect": [20, 0, 20, 20],
                        "resource": "btn", "action": "player.togglePlay", "hoverResource": "btn-hover",
                        "alternate": { "when": "player.playing", "resource": "logo" }
                    },
                    {
                        "type": "Container", "id": "box", "rect": [0, 0, 200, 100],
                        "children": [
                            {
                                "type": "Knob", "id": "k", "rect": [0, 40, 30, 30],
                                "bind": "player.volume", "action": "player.setVolume",
                                "style": { "trackResource": "track", "capResource": "logo" }
                            },
                            { "type": "Animator", "id": "a", "rect": [40, 40, 30, 30], "resource": "strip", "frames": 4 }
                        ]
                    }
                ]
            }"##,
        )
        .expect("resource skin");
        // Image + Button alternate + Knob cap resource.
        assert_eq!(resource_usage_count(&skin.elements, "logo"), 3);
        assert_eq!(resource_usage_count(&skin.elements, "btn"), 1);
        assert_eq!(resource_usage_count(&skin.elements, "btn-hover"), 1);
        assert_eq!(resource_usage_count(&skin.elements, "track"), 1);
        assert_eq!(resource_usage_count(&skin.elements, "strip"), 1);
        assert_eq!(resource_usage_count(&skin.elements, "unused"), 0);
    }
    #[test]
    fn renaming_tokens_and_resources_rewrites_all_element_refs() {
        let mut skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1, "id": "rename-sample", "name": "Rename Sample",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": { "accent": "#ff8800", "hot": "#112233" }, "fonts": {} },
                "resources": {
                    "logo": { "src": "assets/logo.png" },
                    "btn": { "src": "assets/btn.svg" },
                    "btn-hover": { "src": "assets/btn-hover.svg" },
                    "track": { "src": "assets/track.svg" },
                    "strip": { "src": "assets/strip.png" }
                },
                "elements": [
                    { "type": "Image", "id": "img", "rect": [0, 0, 20, 20], "resource": "logo", "color": "accent", "colorPlaying": "accent", "colorPaused": "hot" },
                    {
                        "type": "Button", "id": "b", "rect": [20, 0, 20, 20],
                        "resource": "btn", "action": "player.togglePlay", "hoverResource": "btn-hover",
                        "alternate": { "when": "player.playing", "resource": "logo" }
                    },
                    {
                        "type": "Container", "id": "box", "rect": [0, 0, 200, 100],
                        "children": [
                            { "type": "Text", "id": "t", "rect": [0, 0, 50, 20], "style": { "color": "accent" } },
                            { "type": "Text", "id": "literal", "rect": [0, 20, 50, 20], "style": { "color": "#ffffff" } },
                            { "type": "Slider", "id": "s", "rect": [0, 40, 80, 12], "bind": "player.volume", "action": "player.setVolume", "style": { "trackColor": "accent", "fillColor": "hot", "thumbColor": "#fff" } },
                            { "type": "Spectrum", "id": "sp", "rect": [0, 50, 80, 20], "style": { "lowColor": "accent", "highColor": "hot" } },
                            { "type": "Knob", "id": "k", "rect": [0, 60, 30, 30], "bind": "player.volume", "action": "player.setVolume", "style": { "trackResource": "track", "capResource": "logo" } }
                        ]
                    },
                    { "type": "VuMeter", "id": "vu", "rect": [0, 70, 80, 10], "style": { "lowColor": "accent", "midColor": "hot", "highColor": "accent", "offColor": "off", "peakColor": "accent" } },
                    { "type": "Animator", "id": "a", "rect": [80, 70, 30, 30], "resource": "strip", "frames": 4 }
                ]
            }"##,
        )
        .expect("rename skin");
        let accent_uses = color_token_usage_count(&skin.elements, "accent");
        assert_eq!(accent_uses, 8);
        let changed = rename_color_token_refs(&mut skin.elements, "accent", "brand");
        assert_eq!(changed, accent_uses);
        assert_eq!(color_token_usage_count(&skin.elements, "accent"), 0);
        assert_eq!(
            color_token_usage_count(&skin.elements, "brand"),
            accent_uses
        );
        assert_eq!(color_token_usage_count(&skin.elements, "hot"), 4);
        assert_eq!(color_token_usage_count(&skin.elements, "#fff"), 1);
        assert_eq!(color_token_usage_count(&skin.elements, "#ffffff"), 1);

        let logo_uses = resource_usage_count(&skin.elements, "logo");
        assert_eq!(logo_uses, 3);
        let changed = rename_resource_refs(&mut skin.elements, "logo", "hero");
        assert_eq!(changed, logo_uses);
        assert_eq!(resource_usage_count(&skin.elements, "logo"), 0);
        assert_eq!(resource_usage_count(&skin.elements, "hero"), logo_uses);
        assert_eq!(resource_usage_count(&skin.elements, "btn"), 1);
        assert_eq!(resource_usage_count(&skin.elements, "track"), 1);
        // No-op / missing renames change nothing.
        assert_eq!(
            rename_color_token_refs(&mut skin.elements, "accent", "brand"),
            0
        );
        assert_eq!(rename_resource_refs(&mut skin.elements, "missing", "x"), 0);
    }
    #[test]
    fn element_color_slots_get_set_and_normalize() {
        let mut skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1, "id": "elcolor-sample", "name": "ElColor",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": { "accent": "#ff8800" }, "fonts": {} },
                "elements": [
                    { "type": "Image", "id": "img", "rect": [0, 0, 20, 20], "color": "accent" },
                    { "type": "Text", "id": "t", "rect": [0, 0, 50, 20] },
                    { "type": "Slider", "id": "s", "rect": [0, 30, 80, 12], "bind": "player.volume", "action": "player.setVolume" },
                    { "type": "Spectrum", "id": "sp", "rect": [0, 50, 80, 20] },
                    { "type": "VuMeter", "id": "vu", "rect": [0, 70, 80, 10] },
                    { "type": "Button", "id": "b", "rect": [90, 0, 20, 20], "resource": "x", "action": "player.togglePlay" }
                ]
            }"##,
        )
        .expect("elcolor skin");
        let ids = |id: &str| -> Vec<&'static str> {
            element_color_slots(find_element(&skin.elements, id).expect("element"))
                .iter()
                .map(|slot| slot.id)
                .collect()
        };
        assert_eq!(ids("img"), vec!["color", "color_playing", "color_paused"]);
        assert_eq!(ids("t"), vec!["color"]);
        assert_eq!(ids("s"), vec!["track", "fill", "thumb"]);
        assert_eq!(ids("sp"), vec!["low", "high"]);
        assert_eq!(ids("vu"), vec!["low", "mid", "high", "off", "peak"]);
        assert!(ids("b").is_empty());

        if let Some(element) = find_element_mut(&mut skin.elements, "img") {
            assert_eq!(
                element_color_slot_value(element, "color"),
                Some("accent".to_string())
            );
            assert!(set_element_color_slot(
                element,
                "color_playing",
                Some("#22cc88".into())
            ));
            assert!(set_element_color_slot(element, "color", None));
            assert_eq!(element_color_slot_value(element, "color"), None);
            assert_eq!(
                element_color_slot_value(element, "color_playing"),
                Some("#22cc88".to_string())
            );
            assert!(!set_element_color_slot(
                element,
                "missing",
                Some("x".into())
            ));
        }
        // Optional style objects are created on demand.
        if let Some(element) = find_element_mut(&mut skin.elements, "s") {
            assert_eq!(element_color_slot_value(element, "fill"), None);
            assert!(set_element_color_slot(
                element,
                "fill",
                Some("accent".into())
            ));
            assert_eq!(
                element_color_slot_value(element, "fill"),
                Some("accent".to_string())
            );
            assert!(set_element_color_slot(element, "fill", None));
            assert_eq!(element_color_slot_value(element, "fill"), None);
        }
        if let Some(element) = find_element_mut(&mut skin.elements, "vu") {
            assert!(set_element_color_slot(
                element,
                "peak",
                Some("#ff66cc".into())
            ));
            assert_eq!(
                element_color_slot_value(element, "peak"),
                Some("#ff66cc".to_string())
            );
        }
        if let Some(element) = find_element_mut(&mut skin.elements, "t") {
            assert!(set_element_color_slot(
                element,
                "color",
                Some("accent".into())
            ));
            assert_eq!(
                element_color_slot_value(element, "color"),
                Some("accent".to_string())
            );
        }
        // Input normalization accepts existing tokens or literal CSS colors.
        assert_eq!(
            normalize_element_color(" accent ", &skin),
            Some("accent".to_string())
        );
        assert_eq!(
            normalize_element_color("#22CC88", &skin),
            Some("#22CC88".to_string())
        );
        assert_eq!(
            normalize_element_color("rgb(1, 2, 3)", &skin),
            Some("rgb(1, 2, 3)".to_string())
        );
        assert_eq!(normalize_element_color("missing-token", &skin), None);
        assert_eq!(normalize_element_color("", &skin), None);
    }
    #[test]
    fn next_color_token_name_picks_first_free_color_slot() {
        let mut colors = std::collections::BTreeMap::new();
        assert_eq!(next_color_token_name(&colors), "color-1");
        colors.insert("color-1".to_string(), "#111111".to_string());
        colors.insert("color-2".to_string(), "#222222".to_string());
        assert_eq!(next_color_token_name(&colors), "color-3");
        colors.remove("color-1");
        assert_eq!(next_color_token_name(&colors), "color-1");
    }

    #[test]
    fn tray_tooltip_reflects_track_and_status() {
        assert_eq!(
            tray_tooltip_text(PlaybackStatus::Playing, "  ", "Artist"),
            "momsory"
        );
        assert_eq!(
            tray_tooltip_text(PlaybackStatus::Playing, "02 - Two", "알 수 없는 아티스트"),
            "momsory — 재생 중: 02 - Two — 알 수 없는 아티스트"
        );
        assert_eq!(
            tray_tooltip_text(PlaybackStatus::Paused, "02 - Two", "  "),
            "momsory — 일시정지: 02 - Two"
        );
        assert_eq!(
            tray_tooltip_text(PlaybackStatus::Stopped, " One ", "Artist "),
            "momsory — 정지: One — Artist"
        );
    }

    #[test]
    fn valid_skin_asset_path_accepts_relative_image_paths_only() {
        assert!(valid_skin_asset_path("assets/card-bg.svg"));
        assert!(valid_skin_asset_path("card.PNG"));
        assert!(valid_skin_asset_path("nested/dir/logo.webp"));
        assert!(!valid_skin_asset_path(""));
        assert!(!valid_skin_asset_path("/abs/card.png"));
        assert!(!valid_skin_asset_path("assets\\card.png"));
        assert!(!valid_skin_asset_path("C:/card.png"));
        assert!(!valid_skin_asset_path("assets/../card.png"));
        assert!(!valid_skin_asset_path("./card.png"));
        assert!(!valid_skin_asset_path("assets/card.txt"));
        assert!(!valid_skin_asset_path("assets/card"));
    }

    #[test]
    fn selected_root_ids_skip_descendants_of_selected_containers() {
        use std::collections::BTreeSet;
        let skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1,
                "id": "multi-select-sample",
                "name": "Multi Select",
                "size": { "width": 300, "height": 200 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    { "type": "Container", "id": "panel-a", "rect": [0, 0, 150, 100], "children": [
                        { "type": "Text", "id": "label-a", "rect": [5, 5, 60, 14], "text": "A" },
                        { "type": "Container", "id": "inner-a", "rect": [10, 20, 80, 50], "children": [
                            { "type": "Image", "id": "icon-a", "rect": [2, 2, 10, 10], "color": "bg" }
                        ] }
                    ] },
                    { "type": "Container", "id": "panel-b", "rect": [160, 0, 120, 100], "children": [
                        { "type": "Text", "id": "label-b", "rect": [4, 4, 60, 14], "text": "B" }
                    ] },
                    { "type": "Image", "id": "solo", "rect": [10, 120, 40, 40], "color": "bg" }
                ]
            }"##,
        )
        .expect("sample skin parses");
        let set =
            |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|id| id.to_string()).collect() };
        let roots = |ids: &[&str]| selected_root_ids(&skin.elements, &set(ids));

        // Siblings: every selected element is a drag root, in layer order.
        assert_eq!(
            roots(&["solo", "label-a", "label-b"]),
            strings(&["label-a", "label-b", "solo"])
        );
        // Selecting a container hides its selected descendants but keeps other branches.
        assert_eq!(
            roots(&["panel-a", "label-a", "inner-a", "icon-a", "solo"]),
            strings(&["panel-a", "solo"])
        );
        assert_eq!(
            roots(&["panel-b", "label-b", "solo"]),
            strings(&["panel-b", "solo"])
        );
        // Selecting only a nested child keeps it (its parent is not selected).
        assert_eq!(roots(&["icon-a"]), strings(&["icon-a"]));
        // Unknown ids are ignored; empty selection yields nothing.
        assert_eq!(roots(&["missing", "label-a"]), strings(&["label-a"]));
        assert!(roots(&["missing"]).is_empty());

        // Ancestor chains for group-drag exclusions.
        assert_eq!(
            element_ancestor_ids(&skin.elements, "icon-a"),
            strings(&["panel-a", "inner-a"])
        );
        assert_eq!(
            element_ancestor_ids(&skin.elements, "label-b"),
            strings(&["panel-b"])
        );
        assert!(element_ancestor_ids(&skin.elements, "solo").is_empty());
        assert!(element_ancestor_ids(&skin.elements, "missing").is_empty());
    }

    #[test]
    fn editor_input_session_coalesces_keystrokes_per_field() {
        use super::EditorInputSession;
        let mut session = EditorInputSession::default();
        // Typing in one field: only the first keystroke starts an undo step.
        assert!(session.begin("skin-name"));
        assert!(!session.begin("skin-name"));
        assert!(!session.begin("skin-name"));
        // Another field starts its own undo step even without a blur.
        assert!(session.begin("text"));
        assert!(!session.begin("text"));
        // A different field's blur does not end this session.
        session.end_field("skin-name");
        assert!(!session.begin("text"));
        // Blur / Enter of the active field ends it: next edit is a new step.
        session.end_field("text");
        assert!(session.begin("text"));
        // Any other undoable edit (editor_push_undo calls end) also breaks it.
        session.end();
        assert!(session.begin("text"));
        // Ending an idle session is harmless; switching back and forth in
        // separate sessions records separate steps.
        session.end();
        session.end();
        assert!(session.begin("fallback"));
        assert!(!session.begin("fallback"));
        session.end();
        assert!(session.begin("fallback"));
    }

    #[test]
    fn animator_clocks_are_per_element_and_follow_web_frame_rules() {
        use super::{AnimatorClock, collect_animator_specs};
        use std::time::{Duration, Instant};
        let start = Instant::now();
        // Looping strip: wraps by frame count at floor(elapsed * fps).
        let mut looping = AnimatorClock::new(start, 10.0, 4, true);
        assert_eq!(looping.frame_at(start), 0);
        assert_eq!(looping.frame_at(start + Duration::from_millis(250)), 2);
        assert_eq!(looping.frame_at(start + Duration::from_millis(399)), 3);
        assert_eq!(
            looping.frame_at(start + Duration::from_millis(400)),
            0,
            "4 frames at 10 fps wrap after 400 ms"
        );
        assert_eq!(looping.frame_at(start + Duration::from_millis(950)), 1);
        // Config matching drives restarts on fps / frames / loop changes.
        assert!(looping.matches(10.0, 4, true));
        assert!(!looping.matches(12.0, 4, true));
        assert!(!looping.matches(10.0, 6, true));
        assert!(!looping.matches(10.0, 4, false));
        // One-shot strip stops on its last frame instead of wrapping.
        let one_shot = AnimatorClock::new(start, 10.0, 3, false);
        assert_eq!(one_shot.frame_at(start), 0);
        assert_eq!(one_shot.frame_at(start + Duration::from_millis(250)), 2);
        assert_eq!(one_shot.frame_at(start + Duration::from_secs(60)), 2);
        looping.frame = looping.frame_at(start + Duration::from_millis(250));
        assert_eq!(looping.frame, 2);

        // collect_animator_specs clamps frames/fps, defaults fps 12 and loop
        // true, evaluates playWhen and recurses into nested containers.
        let skin: SkinModel = serde_json::from_str(
            r##"{
                "formatVersion": 1, "id": "anim-sample", "name": "Anim Sample",
                "size": { "width": 200, "height": 100 },
                "theme": { "colors": {}, "fonts": {} },
                "elements": [
                    { "type": "Animator", "id": "loop-a", "rect": [0, 0, 20, 20], "resource": "strip", "frames": 500, "fps": 999 },
                    { "type": "Animator", "id": "slow-b", "rect": [20, 0, 20, 20], "resource": "strip", "frames": 1, "fps": -5, "loop": false },
                    { "type": "Container", "id": "panel", "rect": [0, 30, 100, 50], "children": [
                        { "type": "Animator", "id": "nested-c", "rect": [2, 2, 20, 20], "resource": "strip", "frames": 6, "fps": 8, "playWhen": "player.playing" }
                    ] }
                ]
            }"##,
        )
        .expect("animator sample parses");
        // A real (temp-dir) core provides a default stopped PlayerState.
        let temp = std::env::temp_dir().join(format!(
            "momsory-gpui-anim-clock-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp);
        let core = super::AppCore::new_with_storage(
            Some(temp.join("settings.json")),
            Some(temp.clone()),
            false,
        )
        .expect("temp core");
        let state = core.state();
        let mut specs = Vec::new();
        collect_animator_specs(&skin.elements, &state, false, false, false, &mut specs);
        let ids: Vec<&str> = specs.iter().map(|spec| spec.id.as_str()).collect();
        assert_eq!(ids, ["loop-a", "slow-b", "nested-c"]);
        assert_eq!(specs[0].frames, 64, "frames clamp to 64");
        assert_eq!(specs[0].fps, 60.0, "fps clamp to 60");
        assert!(specs[0].loop_animation);
        assert!(specs[0].running, "no playWhen means always running");
        assert_eq!(specs[1].frames, 2, "frames clamp to 2");
        assert_eq!(specs[1].fps, 1.0, "fps clamp to 1");
        assert!(!specs[1].loop_animation);
        assert_eq!(specs[2].frames, 6);
        assert_eq!(specs[2].fps, 8.0);
        assert!(!specs[2].running, "player.playing is false while stopped");
        // playWhen becomes true when the player is playing.
        let mut playing = core.state();
        playing.status = PlaybackStatus::Playing;
        let mut playing_specs = Vec::new();
        collect_animator_specs(
            &skin.elements,
            &playing,
            false,
            false,
            false,
            &mut playing_specs,
        );
        assert!(playing_specs[2].running);
        // Default fps 12 when omitted, loop true by default.
        let mut default_fps = Vec::new();
        let element: Element = serde_json::from_str(
            r#"{ "type": "Animator", "id": "d", "rect": [0,0,10,10], "resource": "strip", "frames": 5 }"#,
        )
        .expect("animator element");
        collect_animator_specs(&[element], &state, false, false, false, &mut default_fps);
        assert_eq!(default_fps[0].fps, 12.0);
        assert!(default_fps[0].loop_animation);
        assert!(contains_animator(&skin.elements));
        drop(core);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn queue_groups_filtered_keeps_folder_order_and_only_included_tracks() {
        let track = |idx: usize, folder_key: &str, folder_label: &str, title: &str| super::Track {
            id: format!("t{idx}"),
            path: format!("C:/music/{folder_key}/{title}.wav"),
            file_name: format!("{title}.wav"),
            relative_path: format!("{folder_key}/{title}.wav"),
            folder_key: folder_key.to_string(),
            folder_label: folder_label.to_string(),
            cover_path: None,
            title: title.to_string(),
            artist: None,
            album: None,
            duration_ms: 1000,
            track_number: None,
            replaygain_track_gain: None,
            replaygain_track_peak: None,
            replaygain_album_gain: None,
            replaygain_album_peak: None,
        };
        let queue = vec![
            track(0, "C:/music/Alpha", ".", "One"),
            track(1, "C:/music/Alpha", ".", "Two"),
            track(2, "C:/music/Beta", "Beta", "Three"),
            track(3, "C:/music/Beta", "Beta", "Two Too"),
            track(4, "C:/music/Gamma", ".", "Four"),
        ];
        // No filter: queue-order groups; "." labels use the folder leaf name.
        let all = super::group_queue_tracks(&queue, |_| true);
        let shape: Vec<(&str, &str, Vec<usize>)> = all
            .iter()
            .map(|(key, label, items)| {
                (
                    key.as_str(),
                    label.as_str(),
                    items.iter().map(|(index, _)| *index).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                ("C:/music/Alpha", "Alpha", vec![0, 1]),
                ("C:/music/Beta", "Beta", vec![2, 3]),
                ("C:/music/Gamma", "Gamma", vec![4]),
            ]
        );
        // Search matches: groups keep only their matched tracks, groups with
        // no match disappear, and queue indices stay the original positions.
        let matched: Vec<(String, Vec<(usize, String)>)> =
            super::group_queue_tracks(&queue, |index| index == 1 || index == 3 || index == 4)
                .into_iter()
                .map(|(key, _, items)| {
                    (
                        key,
                        items
                            .into_iter()
                            .map(|(index, track)| (index, track.title))
                            .collect(),
                    )
                })
                .collect();
        assert_eq!(
            matched,
            vec![
                ("C:/music/Alpha".to_string(), vec![(1, "Two".to_string())]),
                (
                    "C:/music/Beta".to_string(),
                    vec![(3, "Two Too".to_string())]
                ),
                ("C:/music/Gamma".to_string(), vec![(4, "Four".to_string())]),
            ]
        );
        let only_beta = super::group_queue_tracks(&queue, |index| index == 2);
        assert_eq!(only_beta.len(), 1);
        assert_eq!(only_beta[0].1, "Beta");
        assert!(super::group_queue_tracks(&queue, |_| false).is_empty());
    }

    #[test]
    fn colored_only_queue_filter_combines_with_search_and_empty_messages_match_web() {
        use super::{group_queue_tracks, queue_empty_message, queue_visible_indices};
        let colored = [1usize, 3, 4];
        let is_colored = |index: usize| colored.contains(&index);
        // No query / no filter: the whole queue in order.
        assert_eq!(
            queue_visible_indices(5, None, false, is_colored),
            vec![0, 1, 2, 3, 4]
        );
        // Colored-only filter: only tracks with a custom background color.
        assert_eq!(
            queue_visible_indices(5, None, true, is_colored),
            vec![1, 3, 4]
        );
        // Search matches + colored-only combine as AND (`query_matches` from
        // search_queue, restricted to colored tracks), keeping queue order.
        assert_eq!(
            queue_visible_indices(5, Some(&[1, 2, 3]), true, is_colored),
            vec![1, 3]
        );
        assert!(queue_visible_indices(5, Some(&[0, 2]), true, is_colored).is_empty());
        // Unsorted/duplicate/out-of-range search indices are normalized.
        assert_eq!(
            queue_visible_indices(5, Some(&[4, 1, 1, 99]), true, is_colored),
            vec![1, 4]
        );
        assert_eq!(
            queue_visible_indices(0, None, true, is_colored),
            Vec::<usize>::new()
        );
        // The filtered group list drops folders without colored matches, like
        // the web `galleryGroups`/list derived from `filtered`.
        let groups = group_queue_tracks(
            &(0..5)
                .map(|index| {
                    let folder = if index < 2 {
                        "Alpha"
                    } else if index < 4 {
                        "Beta"
                    } else {
                        "Gamma"
                    };
                    super::Track {
                        id: format!("t{index}"),
                        path: format!("C:/music/{folder}/{index}.wav"),
                        file_name: format!("{index}.wav"),
                        relative_path: format!("{folder}/{index}.wav"),
                        folder_key: format!("C:/music/{folder}"),
                        folder_label: folder.to_string(),
                        cover_path: None,
                        title: format!("T{index}"),
                        artist: None,
                        album: None,
                        duration_ms: 1000,
                        track_number: None,
                        replaygain_track_gain: None,
                        replaygain_track_peak: None,
                        replaygain_album_gain: None,
                        replaygain_album_peak: None,
                    }
                })
                .collect::<Vec<_>>(),
            |index| [1usize, 3, 4].contains(&index),
        );
        let shape: Vec<(&str, Vec<usize>)> = groups
            .iter()
            .map(|(_, label, items)| {
                (
                    label.as_str(),
                    items.iter().map(|(index, _)| *index).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![("Alpha", vec![1]), ("Beta", vec![3]), ("Gamma", vec![4]),]
        );
        // Empty-state texts (web Playlist.svelte): colored-only alone,
        // colored-only + query, and a query with no matches (with syntax hint).
        let (title, hint) = queue_empty_message("", true);
        assert_eq!(title, "색을 지정한 곡이 없습니다.");
        assert_eq!(
            hint,
            Some("곡을 우클릭해 색을 지정하면 여기에만 표시됩니다.")
        );
        let (title, hint) = queue_empty_message("two", true);
        assert_eq!(title, "“two” 검색 결과 중 색을 지정한 곡이 없습니다.");
        assert_eq!(
            hint,
            Some("색 지정 보기를 끄면 검색 결과가 모두 표시됩니다.")
        );
        let (title, hint) = queue_empty_message("zzz", false);
        assert_eq!(title, "“zzz” 검색 결과가 없습니다.");
        assert!(
            hint.expect("search syntax hint")
                .contains("필드 검색: title:")
        );
    }

    #[test]
    fn prototype_state_grid_mode_defaults_off_and_round_trips() {
        use super::PrototypeState;
        // Older gpui-state.json files without `libraryGridTracks` stay folder tiles.
        let old: PrototypeState =
            serde_json::from_str(r#"{"activeTheme":"matcha-grove"}"#).expect("old state");
        assert_eq!(old.active_theme, "matcha-grove");
        assert!(!old.library_grid_tracks);
        assert!(!PrototypeState::default().library_grid_tracks);
        // Saving writes camelCase `libraryGridTracks` next to `activeTheme`.
        let state = PrototypeState {
            active_theme: "midnight-studio".to_string(),
            library_grid_tracks: true,
            window: None,
        };
        let json = serde_json::to_value(&state).expect("serialize");
        assert_eq!(json["activeTheme"], "midnight-studio");
        assert_eq!(json["libraryGridTracks"], true);
        let back: PrototypeState = serde_json::from_str(&json.to_string()).expect("round trip");
        assert_eq!(back.active_theme, "midnight-studio");
        assert!(back.library_grid_tracks);
    }

    #[test]
    fn saved_window_bounds_round_trip_and_clamp_to_display() {
        use super::{SavedWindowBounds, restored_window_geometry, saved_bounds_from_window};
        use gpui_kit::{Bounds, WindowBounds, point, px, size};
        let inner = Bounds {
            origin: point(px(120.), px(90.)),
            size: size(px(1060.), px(680.)),
        };
        let saved = saved_bounds_from_window(WindowBounds::Windowed(inner));
        assert_eq!(
            saved,
            SavedWindowBounds {
                x: 120.0,
                y: 90.0,
                width: 1060.0,
                height: 680.0,
                maximized: false,
            }
        );
        // Maximized/fullscreen keep the restore bounds and set the flag.
        let maximized = saved_bounds_from_window(WindowBounds::Maximized(inner));
        assert!(maximized.maximized);
        assert_eq!(
            (maximized.x, maximized.y, maximized.width, maximized.height),
            (120.0, 90.0, 1060.0, 680.0)
        );
        // Usable geometry inside the display is kept verbatim.
        assert_eq!(
            restored_window_geometry(saved, Some((0.0, 0.0, 1920.0, 1080.0))),
            Some((120.0, 90.0, 1060.0, 680.0))
        );
        // Off-screen positions clamp so the titlebar stays reachable.
        let offscreen = SavedWindowBounds {
            x: 5000.0,
            y: -400.0,
            ..saved
        };
        assert_eq!(
            restored_window_geometry(offscreen, Some((0.0, 0.0, 1920.0, 1080.0))),
            Some((1800.0, 0.0, 1060.0, 680.0))
        );
        // Oversized windows shrink to the display.
        let huge = SavedWindowBounds {
            x: 10.0,
            y: 10.0,
            width: 3000.0,
            height: 2000.0,
            maximized: false,
        };
        assert_eq!(
            restored_window_geometry(huge, Some((0.0, 0.0, 1920.0, 1080.0))),
            Some((10.0, 10.0, 1920.0, 1080.0))
        );
        // Below-minimum / non-finite geometry falls back to the default window.
        assert_eq!(
            restored_window_geometry(
                SavedWindowBounds {
                    width: 500.0,
                    ..saved
                },
                None
            ),
            None
        );
        assert_eq!(
            restored_window_geometry(
                SavedWindowBounds {
                    height: f32::NAN,
                    ..saved
                },
                None
            ),
            None
        );
        assert_eq!(
            restored_window_geometry(saved, None),
            Some((120.0, 90.0, 1060.0, 680.0))
        );
    }

    #[test]
    fn remote_gallery_filters_match_query_terms_and_chips() {
        use super::{
            RemoteSort, filter_remote_plugins, filter_remote_themes, remote_query_matches,
            sort_remote_plugins, sort_remote_themes,
        };
        assert_eq!(super::REMOTE_PAGE_SIZE, 9);
        // Query matching: all whitespace-separated terms, case-insensitive.
        assert!(remote_query_matches("Midnight Studio", ""));
        assert!(remote_query_matches("Midnight Studio", "   "));
        assert!(remote_query_matches("Midnight Studio", "  NIGHT   stu "));
        assert!(!remote_query_matches("Midnight Studio", "night zzz"));
        assert!(!remote_query_matches("", "x"));

        let theme = |id: &str, name: &str, author: &str, tags: &[&str], mode: &str, about: &str| {
            super::RemoteThemeEntry {
                id: id.to_string(),
                name: name.to_string(),
                author: author.to_string(),
                about: about.to_string(),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
                mode: mode.to_string(),
                ..Default::default()
            }
        };
        let themes = vec![
            theme(
                "aurora-dusk",
                "Aurora Dusk",
                "momsory",
                &["dark", "aurora"],
                "dark",
                "Northern lights above a quiet lake",
            ),
            theme(
                "paper-day",
                "Paper Day",
                "momsory",
                &["light", "paper"],
                "light",
                "Warm paper tones",
            ),
            theme(
                "auto-mix",
                "Auto Mix",
                "tester",
                &["auto"],
                "system",
                "Follows Windows",
            ),
        ];
        assert_eq!(filter_remote_themes(&themes, "", None), [0, 1, 2]);
        assert_eq!(filter_remote_themes(&themes, "", Some("dark")), [0]);
        assert_eq!(filter_remote_themes(&themes, "", Some("system")), [2]);
        assert_eq!(filter_remote_themes(&themes, "paper", None), [1]); // tag + about
        assert_eq!(filter_remote_themes(&themes, "TESTER", None), [2]); // author
        assert_eq!(filter_remote_themes(&themes, "dusk mom", None), [0]); // name + author (AND)
        assert_eq!(filter_remote_themes(&themes, "lake", None), [0]); // about
        assert_eq!(
            filter_remote_themes(&themes, "aurora", Some("light")),
            Vec::<usize>::new(),
            "query and chip are combined"
        );
        assert!(filter_remote_themes(&themes, "zzz", None).is_empty());

        // Client-side sort order: 기본 keeps index order, 이름 / 작성자 compare
        // case-insensitively and break ties by id; sorting composes with filters.
        assert_eq!(RemoteSort::default(), RemoteSort::Default);
        assert_eq!(RemoteSort::Default.label(), "기본");
        assert_eq!(RemoteSort::Default.next(), RemoteSort::Name);
        assert_eq!(RemoteSort::Name.next(), RemoteSort::Author);
        assert_eq!(RemoteSort::Author.next(), RemoteSort::Default);
        assert_eq!(
            sort_remote_themes(&themes, vec![0, 1, 2], RemoteSort::Default),
            [0, 1, 2]
        );
        // Aurora Dusk, Auto Mix, Paper Day ("auRora" < "auTo").
        assert_eq!(
            sort_remote_themes(&themes, vec![0, 1, 2], RemoteSort::Name),
            [0, 2, 1]
        );
        // momsory (Aurora Dusk, Paper Day) before tester (Auto Mix).
        assert_eq!(
            sort_remote_themes(&themes, vec![0, 1, 2], RemoteSort::Author),
            [0, 1, 2]
        );
        assert_eq!(
            sort_remote_themes(&themes, vec![2, 1, 0], RemoteSort::Author),
            [0, 1, 2]
        );
        assert_eq!(
            sort_remote_themes(
                &themes,
                filter_remote_themes(&themes, "momsory", None),
                RemoteSort::Name
            ),
            [0, 1]
        );

        let plugin =
            |id: &str, name: &str, kind: &str, author: &str, about: &str, perms: &[&str]| {
                super::RemotePluginEntry {
                    id: id.to_string(),
                    name: name.to_string(),
                    kind: kind.to_string(),
                    author: author.to_string(),
                    about: about.to_string(),
                    permissions: perms.iter().map(|perm| perm.to_string()).collect(),
                    ..Default::default()
                }
            };
        let plugins = vec![
            plugin(
                "warm-sat",
                "Warm Sat",
                "dsp",
                "momsory",
                "Tape saturation",
                &["audio"],
            ),
            plugin(
                "pulse-lines",
                "Pulse Lines",
                "visualizer",
                "tester",
                "Ring visualizer",
                &["spectrum", "storage"],
            ),
            plugin(
                "cover-finder",
                "Album Cover",
                "action",
                "momsory",
                "Find cover art",
                &["network"],
            ),
        ];
        assert_eq!(filter_remote_plugins(&plugins, "", None), [0, 1, 2]);
        assert_eq!(filter_remote_plugins(&plugins, "", Some("visualizer")), [1]);
        assert_eq!(filter_remote_plugins(&plugins, "pulse", None), [1]);
        assert_eq!(filter_remote_plugins(&plugins, "spectrum", None), [1]); // permission token
        assert_eq!(filter_remote_plugins(&plugins, "cover", None), [2]);
        assert_eq!(
            filter_remote_plugins(&plugins, "momsory", Some("action")),
            [2]
        );
        assert!(filter_remote_plugins(&plugins, "momsory", Some("vumeter")).is_empty());
        assert!(filter_remote_plugins(&plugins, "tape dsp", None) == [0]);
        // Plugin sort: Album Cover, Pulse Lines, Warm Sat by name; by author
        // momsory (Album Cover, Warm Sat) before tester (Pulse Lines).
        assert_eq!(
            sort_remote_plugins(&plugins, vec![0, 1, 2], RemoteSort::Default),
            [0, 1, 2]
        );
        assert_eq!(
            sort_remote_plugins(&plugins, vec![0, 1, 2], RemoteSort::Name),
            [2, 1, 0]
        );
        assert_eq!(
            sort_remote_plugins(&plugins, vec![0, 1, 2], RemoteSort::Author),
            [2, 0, 1]
        );
        assert_eq!(
            sort_remote_plugins(
                &plugins,
                filter_remote_plugins(&plugins, "", Some("action")),
                RemoteSort::Name
            ),
            [2]
        );
    }

    #[test]
    fn sidebar_splitter_width_rounds_and_clamps_to_library_range() {
        assert_eq!(
            clamped_sidebar_width(app_core::DEFAULT_LIBRARY_WIDTH, 300.0, 300.0, 1.0),
            310.0
        );
        assert_eq!(clamped_sidebar_width(310.0, 300.0, 360.0, 1.0), 370.0);
        assert_eq!(clamped_sidebar_width(310.0, 300.0, 290.0, 1.0), 300.0);
        assert_eq!(clamped_sidebar_width(310.0, 300.0, 100.0, 1.0), 220.0);
        assert_eq!(clamped_sidebar_width(310.0, 300.0, 900.0, 1.0), 560.0);
        assert_eq!(clamped_sidebar_width(310.0, 300.0, 300.6, 1.0), 311.0);
        // Library on the right: dragging the left-edge splitter left widens it.
        assert_eq!(clamped_sidebar_width(310.0, 900.0, 840.0, -1.0), 370.0);
        assert_eq!(clamped_sidebar_width(310.0, 900.0, 990.0, -1.0), 220.0);
    }

    #[test]
    fn non_player_views_follow_layout_library_side_without_editor_sidebar() {
        let mut layout =
            app_core::LayoutConfig::default_layout(app_core::DEFAULT_LIBRARY_WIDTH, false, false);
        let rightward = [
            "player-top-library-right",
            "player-bottom-library-right",
            "library-right",
        ];
        for preset in [
            "default",
            "player-top",
            "player-top-library-right",
            "player-bottom",
            "player-bottom-library-right",
            "library-right",
        ] {
            layout = layout_for_preset(preset, &layout);
            let right = rightward.contains(&preset);
            assert_eq!(
                non_player_sidebar_on_right(MarketView::Player, &layout.root),
                right
            );
            assert_eq!(
                non_player_sidebar_on_right(MarketView::Themes, &layout.root),
                right
            );
            assert_eq!(
                non_player_sidebar_on_right(MarketView::Plugins, &layout.root),
                right
            );
            // Skin Maker never shows the sidebar, whichever preset is active.
            assert!(!non_player_sidebar_on_right(
                MarketView::Editor,
                &layout.root
            ));
        }
    }

    #[test]
    fn global_shortcuts_match_web_keydown_rules() {
        let modifiers = |control, alt, shift, platform| gpui_kit::Modifiers {
            control,
            alt,
            shift,
            platform,
            ..Default::default()
        };
        let none = modifiers(false, false, false, false);
        // Plain Space toggles play/pause only when no text input is focused.
        assert_eq!(
            global_shortcut_for("space", &none, false),
            Some(GlobalShortcut::TogglePlayback)
        );
        assert_eq!(global_shortcut_for("space", &none, true), None);
        // Modified Space (Shift/Ctrl/Alt/Ctrl+Alt) stays unbound.
        assert_eq!(
            global_shortcut_for("space", &modifiers(false, false, true, false), false),
            None
        );
        assert_eq!(
            global_shortcut_for("space", &modifiers(true, false, false, false), false),
            None
        );
        assert_eq!(
            global_shortcut_for("space", &modifiers(false, true, false, false), false),
            None
        );
        assert_eq!(
            global_shortcut_for("space", &modifiers(true, true, false, false), false),
            None
        );
        assert_eq!(global_shortcut_for("enter", &none, false), None);
        // Ctrl+Q (or platform+Q) quits even while typing or with Shift held.
        assert_eq!(
            global_shortcut_for("q", &modifiers(true, false, false, false), false),
            Some(GlobalShortcut::Quit)
        );
        assert_eq!(
            global_shortcut_for("q", &modifiers(true, false, false, false), true),
            Some(GlobalShortcut::Quit)
        );
        assert_eq!(
            global_shortcut_for("q", &modifiers(false, false, false, true), true),
            Some(GlobalShortcut::Quit)
        );
        assert_eq!(
            global_shortcut_for("q", &modifiers(true, false, true, false), true),
            Some(GlobalShortcut::Quit)
        );
        assert_eq!(global_shortcut_for("q", &none, false), None);
        assert_eq!(
            global_shortcut_for("q", &modifiers(false, false, true, false), false),
            None
        );
        assert_eq!(
            global_shortcut_for("w", &modifiers(true, false, false, false), false),
            None
        );
    }

    #[test]
    fn cover_finder_menu_label_follows_only_the_enabled_cover_finder_plugin() {
        let plugin =
            |id: &str, kind: &str, action: Option<&str>, menu: Option<&str>, enabled: bool| {
                super::PluginInfo {
                    id: id.to_string(),
                    name: format!("{id} name"),
                    version: "0.1.0".to_string(),
                    author: None,
                    description: None,
                    kind: kind.to_string(),
                    action: action.map(str::to_string),
                    menu_label: menu.map(str::to_string),
                    built_in: true,
                    enabled,
                    params: Vec::new(),
                }
            };
        // Disabled cover-finder: no menu entry.
        assert_eq!(
            cover_finder_menu_label(&[plugin(
                "album-cover-finder",
                "action",
                Some("cover-finder"),
                Some("커버 찾기"),
                false
            )]),
            None
        );
        // Enabled cover-finder uses menuLabel (or the plugin name when absent).
        assert_eq!(
            cover_finder_menu_label(&[plugin(
                "album-cover-finder",
                "action",
                Some("cover-finder"),
                Some("커버 찾기"),
                true
            )]),
            Some("커버 찾기".to_string())
        );
        assert_eq!(
            cover_finder_menu_label(&[plugin(
                "album-cover-finder",
                "action",
                Some("cover-finder"),
                None,
                true
            )]),
            Some("album-cover-finder name".to_string())
        );
        // Other actions / kinds never expose the entry.
        assert_eq!(
            cover_finder_menu_label(&[plugin(
                "other-action",
                "action",
                Some("other"),
                Some("다른 작업"),
                true
            )]),
            None
        );
        assert_eq!(
            cover_finder_menu_label(&[plugin(
                "visualizer",
                "visualizer",
                Some("cover-finder"),
                Some("커버 찾기"),
                true
            )]),
            None
        );
    }

    #[test]
    fn file_drop_targets_and_overlay_texts_match_the_web_overlay() {
        use super::{DropPane, drop_target_in_rects, file_drop_overlay_text};
        let library = Some((0.0, 40.0, 300.0, 700.0));
        let playlist = Some((330.0, 340.0, 850.0, 420.0));
        assert_eq!(
            drop_target_in_rects((10.0, 50.0), library, playlist),
            Some(DropPane::Library)
        );
        assert_eq!(drop_target_in_rects((300.0, 50.0), library, playlist), None);
        assert_eq!(
            drop_target_in_rects((400.0, 400.0), library, playlist),
            Some(DropPane::Playlist)
        );
        assert_eq!(
            drop_target_in_rects((400.0, 100.0), library, playlist),
            None
        );
        // Library wins when rectangles overlap.
        assert_eq!(
            drop_target_in_rects((400.0, 400.0), Some((0.0, 0.0, 800.0, 800.0)), playlist),
            Some(DropPane::Library)
        );
        // Missing panes (e.g., Theme Gallery has no playlist panel) never match.
        assert_eq!(drop_target_in_rects((400.0, 400.0), library, None), None);
        let library_text = file_drop_overlay_text(Some(DropPane::Library));
        assert_eq!(library_text.0, "라이브러리에만 추가");
        assert!(library_text.1.contains("재생목록에는 추가하지 않습니다"));
        let playlist_text = file_drop_overlay_text(Some(DropPane::Playlist));
        assert_eq!(playlist_text.0, "재생목록에만 추가");
        assert!(
            playlist_text
                .1
                .contains("라이브러리와 옵션 폴더 목록은 바뀌지 않습니다")
        );
        let generic = file_drop_overlay_text(None);
        assert_eq!(generic.0, "놓을 위치를 선택하세요");
        assert!(generic.1.contains("라이브러리 창에 놓으면"));
    }

    #[test]
    fn watch_sources_follows_the_watch_folders_toggle() {
        let sources = strings(&["C:/Music", "D:/Samples"]);
        assert_eq!(
            watch_sources(true, &sources),
            strings(&["C:/Music", "D:/Samples"])
        );
        assert!(watch_sources(false, &sources).is_empty());
        assert!(watch_sources(true, &[]).is_empty());
        assert!(watch_sources(false, &[]).is_empty());
    }

    #[test]
    fn visualizer_host_state_message_carries_playback_and_track_metadata() {
        let track = super::Track {
            id: "t1".into(),
            path: "C:/music/a.wav".into(),
            file_name: "a.wav".into(),
            relative_path: "a.wav".into(),
            folder_key: "C:/music".into(),
            folder_label: ".".into(),
            cover_path: None,
            title: "Tone".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            duration_ms: 3000,
            track_number: None,
            replaygain_track_gain: None,
            replaygain_track_peak: None,
            replaygain_album_gain: None,
            replaygain_album_peak: None,
        };
        let with_track = visualizer_host_state(true, Some(&track));
        assert_eq!(with_track["type"], "state");
        assert_eq!(with_track["playing"], true);
        assert_eq!(with_track["track"]["id"], "t1");
        assert_eq!(with_track["track"]["title"], "Tone");
        assert_eq!(with_track["track"]["artist"], "Artist");
        assert_eq!(with_track["track"]["album"], "Album");
        assert_eq!(with_track["track"]["durationMs"], 3000);
        let idle = visualizer_host_state(false, None);
        assert_eq!(idle["type"], "state");
        assert_eq!(idle["playing"], false);
        assert!(idle["track"].is_null());
        assert_ne!(with_track.to_string(), idle.to_string());
    }

    #[test]
    fn palette_fonts_carry_the_remaining_stack_as_glyph_fallbacks() {
        let library = crate::palette::load_themes(None);
        let mut palette = library.themes[0];
        palette.font_ui = "Abel";
        palette.font_ui_stack = &["Abel", "Malgun Gothic", "Segoe UI"];
        palette.font_mono = "Courier New";
        palette.font_mono_stack = &["Courier New", "Batang"];
        let ui = palette_ui_font(&palette);
        assert_eq!(ui.family.as_ref(), "Abel");
        assert_eq!(
            ui.fallbacks
                .expect("fallback list")
                .fallback_list()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["Malgun Gothic", "Segoe UI"]
        );
        let mono = palette_mono_font(&palette);
        assert_eq!(mono.family.as_ref(), "Courier New");
        assert_eq!(
            mono.fallbacks
                .expect("mono fallback list")
                .fallback_list()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["Batang"]
        );
        // Primary-only / empty stacks need no explicit fallback list (the
        // system fallback still applies), and the primary is matched
        // case-insensitively.
        assert!(palette_fallbacks(&["Abel"], "Abel").is_none());
        assert!(palette_fallbacks(&[], "Segoe UI").is_none());
        assert_eq!(
            palette_fallbacks(&["abel", "ABEL", "Segoe UI"], "Abel")
                .unwrap()
                .fallback_list(),
            &["Segoe UI".to_string()]
        );
        let mut empty = palette;
        empty.font_ui = "";
        empty.font_ui_stack = &[];
        assert_eq!(palette_ui_font(&empty).family.as_ref(), "Segoe UI");
        empty.font_mono = "";
        assert_eq!(palette_mono_font(&empty).family.as_ref(), "Cascadia Mono");
    }

    #[test]
    fn layout_presets_port_the_web_arrangements_and_preserve_sizes_and_hidden_flags() {
        use app_core::{LayoutConfig, LayoutDirection, LayoutNode, LayoutSize, PanelId};
        let current = LayoutConfig::default_layout(432.0, true, true);
        fn collect_panels(node: &LayoutNode, out: &mut Vec<PanelId>) {
            match node {
                LayoutNode::Panel { panel, .. } => out.push(*panel),
                LayoutNode::Split { children, .. } => {
                    for child in children {
                        collect_panels(child, out);
                    }
                }
            }
        }
        let presets = [
            "default",
            "player-top",
            "player-top-library-right",
            "player-bottom",
            "player-bottom-library-right",
            "library-right",
        ];
        for preset in presets {
            let layout = layout_for_preset(preset, &current);
            assert_eq!(layout.preset, preset);
            assert_eq!(layout.version, app_core::LAYOUT_VERSION);
            assert!(layout.clone().normalized().is_ok(), "{preset}");
            // Hidden flags and the tuned library width survive preset switches.
            assert!(layout.panel_hidden(PanelId::Library), "{preset}");
            assert!(layout.panel_hidden(PanelId::Playlist), "{preset}");
            assert_eq!(layout.library_width(), Some(432.0), "{preset}");
            let mut order = Vec::new();
            collect_panels(&layout.root, &mut order);
            assert_eq!(order.len(), 3, "{preset}: {order:?}");
        }
        // Unknown ids fall back to the default arrangement.
        let fallback = layout_for_preset("nope", &current);
        assert_eq!(fallback.preset, "default");

        // Default: library left, player above playlist on the right.
        let default = layout_for_preset("default", &current);
        assert!(!layout_player_full_width(&default.root));
        assert!(!layout_library_on_right(&default.root));
        match &default.root {
            LayoutNode::Split {
                direction: LayoutDirection::Row,
                children,
                ..
            } => {
                assert!(matches!(
                    children[0],
                    LayoutNode::Panel {
                        panel: PanelId::Library,
                        ..
                    }
                ));
                match &children[1] {
                    LayoutNode::Split {
                        direction: LayoutDirection::Column,
                        sizes,
                        children,
                    } => {
                        assert_eq!(sizes, &[LayoutSize::Auto, LayoutSize::Fill]);
                        assert!(matches!(
                            children[0],
                            LayoutNode::Panel {
                                panel: PanelId::Player,
                                ..
                            }
                        ));
                        assert!(matches!(
                            children[1],
                            LayoutNode::Panel {
                                panel: PanelId::Playlist,
                                ..
                            }
                        ));
                    }
                    other => panic!("unexpected default right side: {other:?}"),
                }
            }
            other => panic!("unexpected default root: {other:?}"),
        }

        // player-top: full-width player above [library][playlist].
        let player_top = layout_for_preset("player-top", &current);
        assert!(layout_player_full_width(&player_top.root));
        assert!(!layout_library_on_right(&player_top.root));
        // player-top-library-right: playlist left, library right in the bottom row.
        let player_top_right = layout_for_preset("player-top-library-right", &current);
        assert!(layout_player_full_width(&player_top_right.root));
        assert!(layout_library_on_right(&player_top_right.root));
        // player-bottom variants put the full-width player below the row.
        let player_bottom = layout_for_preset("player-bottom", &current);
        assert!(layout_player_full_width(&player_bottom.root));
        assert!(!layout_library_on_right(&player_bottom.root));
        assert!(layout_library_on_right(
            &layout_for_preset("player-bottom-library-right", &current).root
        ));
        // library-right: [player/playlist column][library].
        let library_right = layout_for_preset("library-right", &current);
        assert!(!layout_player_full_width(&library_right.root));
        assert!(layout_library_on_right(&library_right.root));
        match &library_right.root {
            LayoutNode::Split { children, .. } => {
                assert!(matches!(
                    children[1],
                    LayoutNode::Panel {
                        panel: PanelId::Library,
                        ..
                    }
                ));
            }
            other => panic!("unexpected library-right root: {other:?}"),
        }
        // Labels match the web menu; unknown/custom shows 사용자 지정.
        assert_eq!(layout_preset_label("library-right"), "라이브러리 오른쪽");
        assert_eq!(layout_preset_label("custom"), "사용자 지정");
    }
}
