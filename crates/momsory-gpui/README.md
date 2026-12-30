# momsory-gpui — native GPUI prototype

A separate native window for momsory, built on **Rust + GPUI + gpui-kit 1.1.0**
instead of Tauri + WebView2 + Svelte. It reuses the existing Rust core
(`app-core`, `audio-core`, `skin-core`) and never touches the real Tauri app's
`%APPDATA%\com.momsory.desktop` data.

The Tauri app and its release pipeline are untouched; this crate is the
go/no-go prototype before porting the rest of the UI.

## Run

```powershell
cargo run -p momsory-gpui -- "C:\Music"
# or
$env:MOMSORY_GPUI_MUSIC = "C:\Music;D:\Samples"
$env:MOMSORY_GPUI_CONFIG = "C:\temp\momsory-gpui\settings.json"  # optional
cargo run -p momsory-gpui
```

Settings default to `%LOCALAPPDATA%\momsory-gpui\settings.json`.

## What this first milestone proves

- Native GPUI window (`TitleBar`, dark/light themes) with no WebView2 processes
- `AppCore` playback: library scan, click-to-play, auto-advance, play/pause,
  previous/next/stop, mute, 30 Hz `tick()` pumped from a GPUI task
- `gpui-kit` `Slider` for seek (drag preview + commit on release) and volume
- Live 32-band spectrum from `TickResult`, cover thumbnails via
  `read_cover_thumb_bytes` + `gpui::Image`
- Library sidebar with `Input` search (ASCII and Korean paste verified),
  folder grouping/counts, cached folder cover thumbnails, and the same 3 views
  as the Tauri app (`AppCore::set_library_view`, persisted):
  - **list**: collapsible folder headers + track rows, click to play
  - **grid**: square cover tiles with count badges; click plays the folder's
    first track; current folder highlighted. In grid view the header shows a
    `폴더` / `트랙` mode button (`lib-grid-mode`, persisted as
    `libraryGridTracks` in `gpui-state.json`; older state files default to
    `폴더`): `트랙` switches the grid to **track tiles** — one square tile per
    track in folder order (cover or music placeholder, duration badge,
    `▶ 재생 중` badge + accent border for the current track, title and
    `folder · time` caption). Clicking a tile plays the track, right-click
    opens the track context menu (background colors, `▶ 재생`, `폴더에서
    보기`), the ⋮⋮ grip drags it onto another tile of the same folder to
    reorder (`AppCore::set_library_track_order`), the tile body drags it to
    the playlist, and library search filters the tiles through the same
    folder groups
  - **thumbnail tracks**: wide cover cards; clicking a card expands/collapses
    its track list below (current track highlighted)
  - **folder reorder**: the grip handle (⋮⋮) on folder headers, grid tiles and
    thumbnail cards drags a folder onto another folder
    (`AppCore::set_library_folder_order`, persisted as `libraryFolderOrder`);
    the order applies to all three library views and leaves the playlist
    untouched
  - **track reorder**: the grip handle (⋮⋮) at the end of each track row in the
    list and thumbnail-track views (and on each tile in grid `트랙` mode)
    drags a track onto another row/tile of the same folder
    (`AppCore::set_library_track_order`, persisted as `libraryTrackOrder`;
    remove + insert-at-target like the queue's `move_track`). Cross-folder
    drops are ignored, the playlist queue / `trackOrder` is untouched, and the
    order survives rescans and restarts. Dragging the row body still appends
    the track to the playlist. Verified in grid track-tile mode: grid view +
    `트랙` mode persisted across a restart, dragging the `01 - One` grip onto
    the `02 - Two` tile saved `02 - Two`, `01 - One` in `libraryTrackOrder`
    (queue order unchanged, toast `트랙 순서 변경: 01 - One`), a cross-folder
    drop from Beta's `03 - Three` onto an Alpha tile was ignored, and
    right-clicking a tile opened the track menu
  - `SKIN` row cycles `default` (Modern template) → `odyssey` → user skins via
    `AppCore::set_skin` (persisted)
  - **Panel layout presets** (`ui.openLayout` skin button; `PlayerState.layout`
    / `AppCore::set_layout`, persisted): the Player view renders the versioned
    `LayoutConfig` tree (`LayoutNode::Split` row/column + panel leaves, hidden
    flags skipped) instead of a fixed stack. The `ui.openLayout` action opens
    the **화면 레이아웃** popover anchored at the clicked skin button like the
    web `LayoutMenu` (left edge = click x − 268, top = click y + 6, clamped to
    the viewport; keyboard activation falls back to the top-right under the
    titlebar): header with the current preset label, six
    preset rows with the web descriptions and active highlight, `기본값으로
    초기화` button, `on_mouse_down_out` close): `기본` (library left, player
    above playlist), `플레이어 상단` (full-width player top, `[library]
    [playlist]` below), `플레이어 상단 · 라이브러리 우측` (`[playlist]
    [library]`), `플레이어 하단`, `플레이어 하단 · 라이브러리 우측`, and
    `라이브러리 오른쪽` (`[player/playlist column][library]`).
    `layout_for_preset` mirrors the web `layoutForPreset`: switching presets
    preserves hidden flags and the tuned library width, unknown ids fall back
    to `기본`, and column splits lock the player to its natural height with the
    playlist filling the rest. `ui.toggleLibrary` / `ui.togglePlaylist` now go
    through `AppCore::set_library_hidden` / `set_playlist_hidden` so the saved
    tree stays authoritative. The player stage width follows the placement
    (full window width for `player-top*` / `player-bottom*`, otherwise window
    minus sidebar and 28 px padding); the sidebar flips its border and
    splitter handle to the left edge (drag sign inverted) when the library sits
    on the right. Verified in the GUI: default rendered unchanged; choosing
    `플레이어 상단` re-laid the player full-width above `[library][playlist]`
    (`화면 레이아웃: 플레이어 상단`); `플레이어 하단 · 라이브러리 우측` put the
    playlist top-left and the library top-right above the full-width player;
    `라이브러리 오른쪽` put the sidebar on the right with the player/playlist
    column left; dragging the right-side sidebar's left-edge splitter 878→798
    widened it to 390 px (`libraryWidth: 390`, root sizes `["fill",390]`),
    restart restored the `library-right` layout and 390 px width, and the
    popover's `기본값으로 초기화` restored the default layout, 310 px width and
    unhidden panels (`화면 레이아웃 초기화`). The popover anchored at the
    clicked layout button (menu left 807 / top 104 at button (1075, 98)),
    dragging the sidebar splitter 318→418 set 410 px, and a double-click on the
    splitter reset it to 310 px (`라이브러리 너비 초기화: 310px`). Unit tests
    cover all six preset trees, preserved hidden flags/width, normalization,
    player full-width and library-on-right detection and splitter drag
    rounding/clamping. Theme Gallery and Plugin Market keep their sidebar +
    content split but follow the layout's library placement (left/right side,
    width, hidden), so the sidebar flips to the right and keeps the
    left-edge splitter when `라이브러리 오른쪽` / `* · 라이브러리 우측` is active
    (Skin Maker stays a full-window editor without the sidebar). Verified in
    the GUI: after choosing `라이브러리 오른쪽` in Player, Theme Gallery and
    Plugin Market rendered the sidebar on the right (border/splitter on its
    left edge); dragging the splitter left in Plugin Market committed 390 px
    (`libraryWidth: 390`, root sizes `["fill", 390]`) and a restart restored
    the right sidebar at 390 px in Player, Theme Gallery and Plugin Market;
    a fresh default config kept Theme Gallery / Plugin Market at the left
    310 px sidebar, and Skin Maker showed no sidebar in either layout
  - **Resizable sidebar**: the sidebar width follows `PlayerState.library_width`
    (`AppCore::library_width`, default 310 px, clamped 220–560 px, loaded from
    settings). The 8 px splitter handle on the sidebar's right edge
    (`sidebar-resize-handle`, `CursorStyle::ResizeColumn`, accent hover) starts
    a drag; a full-window overlay previews the rounded/clamped width live
    (`sidebar_resize`), the player stage and active skin resize with it, and
    release commits through `AppCore::set_library_width` (persisted as
    `libraryWidth` and in the stored layout tree; restored on restart).
    Double-click the splitter to reset the width to 310 px
    (`라이브러리 너비 초기화: 310px`, via `set_library_width(310)`). Hidden
    sidebar / Skin Maker report width 0. Verified in the GUI: fresh settings
    started at 310 px; dragging the handle from 318 → 468 committed 459 px
    (`libraryWidth: 459`, layout `[459,"fill"]`) and the Modern stage/playlist
    shrank; restart restored 459 px; dragging left to 108 clamped to 220 px
    (`libraryWidth: 220`) and restart restored 220 px with a wider stage.
    Unit test covers drag rounding and clamping
- **Window shortcuts** (root `on_key_down` listener on the focusable app root
  `root_focus`, matching `App.svelte`'s `handleKeydown`): plain **Space**
  toggles play/pause unless a text input has focus (so spaces can be typed in
  searches and editors) and ignores key repeats like the web
  `!event.repeat`; **Ctrl+Q** (or Win/Cmd+Q) quits immediately even while
  typing. The root is tracked with `track_focus(&root_focus)` and focused at
  startup; because `gpui-kit` wraps the app in its `Root` layer, a focused
  root is what puts the listener on GPUI's key dispatch path. A left click
  outside a text input returns focus to the root (`window.default_prevented()`
  tells input clicks apart — `gpui-kit` inputs call `prevent_default()` on
  clicks inside them), mirroring the DOM blur when clicking outside an input;
  `text_input_focused` checks all 21 app inputs plus the appearance color
  inputs. Unit test covers the shortcut mapping (`global_shortcut_for`); GUI
  verified with a 3-second WAV track: Space started playback (pause icon,
  `재생 중`, 0:01/0:03), Space paused it (`일시정지`), typing `a b` into the
  focused library search kept playback paused (search `a b` with focus
  border), clicking the sidebar background unfocused the input and Space
  resumed playback (0:02/0:03), and Ctrl+Q while the search input was focused
  exited the process
- **Window geometry restore** (`gpui-state.json` `window`): the tick observes
  `Window::window_bounds()` (restore bounds + maximized/fullscreen flag) and
  saves `{ x, y, width, height, maximized }` once the geometry has been stable
  for 500 ms, so a drag or resize writes once instead of every frame. On
  launch `restore_window_bounds` rejects non-finite or below-minimum
  (940×620) geometry, shrinks oversized windows and clamps off-screen
  positions to the display containing the saved origin (else the primary
  display) so the titlebar stays reachable, and opens
  `WindowBounds::Windowed` or `WindowBounds::Maximized`; missing/invalid state
  falls back to the centered 1180×760 window. Unit tests cover
  `saved_bounds_from_window` (windowed vs maximized restore bounds) and
  `restored_window_geometry` clamping/fallbacks. GUI verified: moving/resizing
  the window to outer `110,70 1080×700` saved inner `x=118 y=74 w=1064 h=692`
  and a restart restored the exact outer rect; `SW_MAXIMIZE` saved
  `maximized: true` with the same restore bounds, and the next launch opened
  zoomed (`IsZoomed`) with those restore bounds
- Playlist panel (queue) grouped by folder with the same 4 views as the Tauri
  app (`AppCore::set_playlist_view`, persisted and restored on restart):
  - **list**: collapsible folder headers + rows (index, title, artist, time)
  - **gallery**: responsive square cover cards (folder cover, play badge, count,
    meta + full track list)
  - **thumbnail list**: wide album headers with the cover as background and
    track rows underneath
  - **masonry**: the same folder cards packed into the shortest column
    (`3열` at the default 1180px window, more when the library is hidden)
  - header shows per-view counts and view-switch buttons; folder headers/cards
    collapse; `✕` removes a track or a folder from the queue (asks for
    confirmation while `삭제 전 확인` is on — see below)
  - **drag to reorder**: drag a track row onto another row of the same folder
    (`AppCore::move_track`; non-contiguous groups swap their queue slots so the
    folder keeps its place) and drag a folder header / card onto another folder
    (`AppCore::move_folder`); accent highlight marks valid targets; order is
    persisted (`trackOrder`)
  - **drag from the library**: drag a library track, folder header, grid tile or
    thumbnail card onto the playlist to append it
    (`add_library_paths_to_playlist`, duplicate-safe, with a drag chip preview)
  - **search** (`검색 · artist:값 -제외` input in the header): uses
    `AppCore::search_queue` advanced syntax (words, `"phrase"`, `-exclude`,
    `title:/artist:/album:/file:/folder:/ext:`). Tauri parity: while a query is
    active the selected view stays active and keeps the normal folder groups,
    restricted to the matching tracks (`queue_groups_filtered`: queue order,
    groups without matches are omitted, header shows `N / M곡 · 검색` and each
    folder header/card shows only its match count). Every group with matches
    is shown **expanded** while searching even if it was collapsed before
    (`collapsed_queue` is ignored for display during search but still toggled
    by header clicks and re-applied when the query is cleared), matching the
    web `isGroupCollapsed`. Verified with two folders (Alpha: `01 - One`,
    `02 - Two`; Beta: `03 - Three`, `04 - Two Too`): with Alpha collapsed,
    `one` showed only the expanded Alpha group with `01 - One` (`1 / 4곡 ·
    검색`), clearing re-collapsed Alpha; `two` in the thumbnail list showed
    both thumbnail sections with one matching row each; `one` in the gallery
    showed a single Alpha card (`1곡`, row `01 - One`); clearing restored the
    full cards; `zzz` showed `0 / 4곡 · 검색` with the empty-result message
    (now with the web syntax hint `필드 검색: title: artist: album: file:
    path: folder: ext: · 제외: -단어 · 문구: "여러 단어"`)
  - **colored-only filter** (palette button next to the search box, Tauri
    Playlist's `onlyColored`): toggles a view filter that keeps only queue
    tracks with a custom background color (`settings.trackColors`, set via the
    right-click `배경색` menu); it is not persisted and combines with the
    search query as AND. Header counts show `N / M곡 · 색 지정`,
    `N / M곡 · 검색 · 색 지정` (both active) or the normal per-view counts;
    every playlist view renders the restricted folder groups (empty folders
    disappear; the colored-only filter respects stored folder collapse state
    while a search query still forces groups expanded). Empty states match the
    web: `색을 지정한 곡이 없습니다.` + `곡을 우클릭해 색을 지정하면 여기에만
    표시됩니다.`, `“query” 검색 결과 중 색을 지정한 곡이 없습니다.` + `색 지정
    보기를 끄면 검색 결과가 모두 표시됩니다.`. Verified in the GUI with four
    tracks across Alpha/Beta and two colored rows (`02 - Two`, `03 - Three`):
    toggling showed the highlighted palette button, `2 / 4곡 · 색 지정` and
    only those two rows (Alpha/Beta headers `1곡` each); typing `two` showed
    `1 / 4곡 · 검색 · 색 지정` with only Alpha `02 - Two`; `zzz` showed
    `0 / 4곡 · 검색 · 색 지정` with the combined empty message; a fresh
    `trackColors: {}` profile showed `0 / 4곡 · 색 지정` with the colored-only
    empty message (unit test covers the AND filter, index normalization,
    filtered grouping and all three empty texts)
  - **sort menu** (`↕` button): 제목/아티스트/앨범/시간/파일명/폴더 sort via
    `AppCore::sort_queue` plus an ascending/descending button that re-sorts
    immediately; the active key gets a check mark and the order persists
  - **smart playlists** (bookmark button): saves the current query under a name
    (`save_smart_playlist`; Enter in the name field also saves, an existing
    name is overwritten), lists saved queries with an active highlight, click
    to apply (fills the search box), `⟳` on a row whose query differs from the
    current search overwrites that playlist with the current query
    (`overwrite_smart_playlist`), the pen button starts **rename mode**
    (`이름 변경 중: <old>` + input prefilled with the old name, `이름 저장`
    (`smart-rename-save`) / `취소`; Enter also saves): `rename_smart_playlist`
    validates empty/over-40-char names and case-insensitive collisions, keeps
    the query and list position, updates casing on a case-only rename, persists
    to `smartPlaylists` and shows `스마트 재생목록 이름 변경: old → new`;
    closing the menu, applying a query or deleting the renamed entry cancels
    rename mode, `✕` deletes (`delete_smart_playlist`)
  - **M3U menu** (`…` button): editable path input (defaults to
    `<config dir>/playlists/momsory.m3u`) with `M3U 저장` / `M3U 열기`
    (`AppCore::export_m3u` / `import_m3u`), Enter opens, plus the remembered
    `m3u_paths` list (click a row to import; missing files are dropped by
    `sync_m3u_paths`). Export writes 8 tracks; importing adds only missing
    tracks (`N곡 추가됨`) and the view/m3u state persists across restart
- **Track context menu & colors**: right-click any library track row (list /
  thumbnail views / grid track tiles) or playlist track row (list / gallery
  cards / thumbnail list) to open a popup at the cursor (clamped to the window,
  `on_mouse_down_out` closes it):
  - **배경색**: `∅` (기본) + 8 dark presets matching the Tauri
    `TrackColorMenu` (빨강 `#7a2b3a` … 분홍 `#7a3563`) + a custom `#rrggbb`
    input (Enter or `적용`; a missing `#` is added, invalid values show the
    `AppCore` error inside the menu). Values go through
    `AppCore::set_track_color` into `settings.trackColors` and color the track
    in every library/playlist view; light custom colors (relative luminance
    > 0.42) automatically switch the row text to dark ink
  - **▶ 재생** (library path or queue index) and **폴더에서 보기**
    (`explorer /select,"<path>"` via `raw_arg`)
  - **커버 찾기** (`album-cover-finder` action plugin): when the built-in
    `album-cover-finder` plugin is enabled (Plugin Market `사용`,
    `actionPluginsEnabled`) the menu shows its `menuLabel` (`커버 찾기`).
    Clicking closes the menu, builds the `CoverQuery` with
    `AppCore::cover_query_for_track`, runs `app_core::cover_finder::fetch_cover`
    on GPUI's background executor (iTunes Search API, off the UI thread), then
    applies the download on the UI thread with
    `AppCore::apply_downloaded_cover` (writes `cover.jpg` or a dated
    `cover-YYYY-MM-DD-N` into the track folder, refreshes covers/state) and
    shows `앨범 커버 찾음: artist · album (iTunes) — N곡 커버 갱신` (or
    `커버 찾기 실패: …`). `cover_finder_menu_label` matches only an enabled
    `action` plugin with `action == "cover-finder"` (menuLabel, falling back to
    the plugin name). Verified in the GUI with a `Come Together.wav` fixture:
    enabling `앨범 커버 찾기` in the Plugin Market and clicking `커버 찾기`
    downloaded `cover.jpg` into the fixture folder and showed `앨범 커버 찾음:
    The Beatles · Abbey Road (Remastered) (iTunes) — 1곡 커버 갱신`. Unit test
    covers the label lookup (disabled / other actions / other kinds ignored).
  - **재생목록에서 삭제** (queue rows only)
- **Delete confirmation**: while the `삭제 전 확인` option is on
  (`confirm_delete`, default on) removing a queue track/folder from `✕` or the
  context menu opens a modal confirm dialog (`취소` / `삭제`; original files
  are untouched); turning the option off removes immediately
- **Declarative `SkinRenderer` in GPUI** (`src/skin_render.rs` + `skin_element`
  in `src/ui.rs`): loads the active `SkinBundle` through `app-core`/`skin-core`
  (Modern template when `active_skin == "default"`, built-in Odyssey, user
  skins) and paints it at the stage size chosen by `responsive_skin_size`
  (web `SkinRenderer`): responsive skins (the default) stretch their width to
  the stage width, never below the authored `size.width`, and keep the authored
  height; fixed (`responsive: false`) skins keep their authored size. Top-level
  elements then re-flow with `skin_core::layout::resize_skin` (anchors/stretch).
  Supported elements:
  - `Image`: resource or flat color token, `colorPlaying`/`colorPaused`,
    `visibleWhen`, opacity, radius, and `inset` 9-slice (SVG rasterized at
    1x and bitmap resources PNG/JPEG/WebP/GIF/BMP/… decoded with `image`,
    composited and cached per target size + inset; corners keep source pixel
    size, edges/center stretch). Verified in the GUI with a fixture user skin:
    a 64×64 PNG frame with `inset: [16,16,16,16]` rendered at 440×150 and
    210×90 with fixed 16 px corner blocks, horizontally/vertically stretched
    striped edges and a stretched center (white circle → ellipse), plus a
    non-inset image stretched whole; Odyssey's SVG `module.svg` 9-slice
    panels still rendered after the refactor. Unit tests cover corner/edge/
    center mapping, targets smaller than the insets, zero insets and PNG
    decoding
  - `Text`: all text bindings (track/player), fallbacks, font tokens +
    `fontSize`, token/literal colors, align, uppercase, opacity, ellipsis
  - `Button`: `alternate` (play→pause), `disabledWhen`/`disabledResource`,
    `activeWhen` highlight; actions wired to `AppCore` (togglePlay, play, pause,
    next, previous, stop, shuffle, repeat cycle, EQ panel toggle, ReplayGain cycle,
    mute, `ui.toggleLibrary`/`ui.togglePlaylist`, `ui.openOptions`,
    `ui.openLayout`, `window.minimize`, `window.close`)
  - `Slider`/`SeekBar`: bound to the shared seek/volume `SliderState`s
  - `CoverArt`: cover thumbnail, vinyl/note placeholders
  - `Spectrum`: bars, gap, low→high color gradient from `TickResult`
  - `Knob`: same geometry as the web `SkinKnob` (270° ring from 135°, round
    caps, vector cap + indicator, optional `trackResource` dial backdrop and
    `capResource` clipped round); drag vertically (140 px = full range; volume
    applies live, `player.seek` previews then seeks on release) and mouse wheel
    (1% per notch for volume, 2% of range for seek). A full-window drag overlay
    captures the pointer while dragging. **Value tooltip**: a floating bubble
    (`skin-knob-tooltip`, panelAlt fill, accent border, mono text) shows the
    knob's value while dragging and briefly afterwards — 220 ms after a drag
    release, 900 ms after a wheel notch, 850 ms after an arrow-key nudge
    (`format_control_tooltip`: volume-style knobs show 0..100, seek knobs show
    `m:ss` clamped to the duration; timed bubbles expire in `on_tick`). It sits
    above the knob and drops below it when the knob is within 34 px of the skin
    top, clamped to the skin width. Knobs are also keyboard-focusable:
    clicking a knob focuses it (accent focus ring), `←`/`↓` step −1% (volume)
    or −2% of range (seek), `→`/`↑` step +1%/+2%, Shift makes steps 5× larger
    (`0.05` for volume, 10% of range for seek), and the bound action is applied
    live (seek previews none and commits immediately). All knobs share one
    focus handle, so `focus_knob` remembers the clicked knob's id, rect and
    bindings and the key listener nudges that knob (in multi-knob skins the
    arrows used to go to whichever knob rendered last)
  - `VuMeter`: LED segments (`segments` 4–32, mono/stereo, horizontal rows or
    vertical columns filling bottom-to-top) driven by `TickResult.levels` with
    the web runtime's fast-attack/slow-release ballistics, 650 ms peak hold and
    low/mid/high color zones + peak segment
  - `Animator`: horizontal sprite strip clipped to its rect. Every strip has
    its **own clock** (web `SkinAnimator` parity, `AnimatorClock` keyed by
    element id): it starts when the strip becomes active (`playWhen` true or
    absent — regardless of playback), advances `floor(elapsed × fps)` frames
    (frames 2–64, fps 1–60, default 12), loops or stops on the last frame
    (one-shot strips stop repainting once they reach it), resets to frame 0
    while `playWhen` is false and restarts from 0 when it turns true again or
    when `fps`/`frames`/`loop` change; a skin reload restarts all strips, and
    starting/stopping playback no longer resets unrelated strips. Clocks are
    advanced once per 30 Hz tick (`update_animator_clocks`) for the live skin
    or, while the Skin Maker is open, the editor draft, and the tick notifies
    only when a visible frame or the set of running strips changed. The
    editor preview uses the draft's own resources (`editor.preview_skin`);
    verified with a custom `anim-demo` skin (1 fps loop, 4 fps loop, 2 fps
    one-shot, 2 fps `playWhen: player.playing`): the one-shot reached its last
    frame and stayed there while the loops kept cycling at their own rates;
    starting playback animated the `playWhen` strip (frames 0→1→3) without
    resetting the others; pausing returned it to frame 0 while the loops kept
    going
  - `Container`: nested absolute children, clip, radius
  - SVG resources are rasterized at 2× with `resvg` into PNG so stretched
    backgrounds/modules/icons stay crisp (GPUI's built-in SVG path is 1×)
  - The skin's own `stage-controls` buttons work: hiding the library resizes
    the skin stage live; hiding the playlist collapses the queue panel
- **Equalizer panel** (toggled by the skin's `player.toggleEq` action /
  `player.eqOpen` binding): 10 vertical `gpui-kit` sliders (−12..+12 dB, 0.5 dB
  step) with gain labels (boost amber / cut blue), the 8 web presets (Flat,
  Rock, Pop, Jazz, Classical, Bass Boost, Vocal, Electronic) plus live
  `사용자 지정` detection, `초기화`, and an ON/OFF power button
  (`set_eq_enabled`); band changes call `set_eq_gains` and persist to
  `eqGains`/`eqEnabled`
- **Folder watching** (`src/watcher.rs`, port of `src-tauri/src/watcher.rs`):
  when `watchFolders` is on (default) a dedicated `momsory-watch` thread uses
  `notify` 9 to recursively watch every library source folder (the parent
  folder for single-file sources). Events are debounced for 0.9 s (poll
  0.2 s) and drained non-blockingly by the GPUI tick, which applies
  incremental batches with `AppCore::apply_fs_changes(&paths)` on the UI
  thread; a reconfigured watcher (sources added/removed, watching re-enabled,
  backend overflow) sends a full batch that runs `AppCore::rescan_sources()`.
  Each change refreshes the state, library covers and a notice
  (`폴더 변경 반영: +N -M ~K`). Startup uses `watch_initial` (no redundant full
  rescan); switching watching off syncs an empty watch list. Verified in the
  GUI: copying `tone.wav` to `added.wav` while running added the track to the
  library and playlist (`+1 -0 ~0`), deleting it removed it (`+0 -1 ~0`);
  toggling `폴더 변경 감시` off and creating `toggle.wav` showed no change,
  and re-enabling ran a full rescan that added `toggle` (`+1 -0 ~0`). Unit
  test drives the real watcher thread (create/remove batches, the 0.9 s
  full-rescan batch after `sync`, silence after `sync(vec![])`); a UI unit
  test covers the `watch_sources` toggle mapping
- **Background library scans** (`src/scan.rs`, port of the Tauri host's
  `momsory-scan` / `momsory-add-scan` threads): when no CLI /
  `MOMSORY_GPUI_MUSIC` startup paths are given, `main.rs` opens the window
  with `AppCore::new_deferred_with_storage` and the UI tick starts
  `begin_scan` + `run_background_scan` on a worker thread (progress throttled
  to ~10 Hz with the first/last tick always sent), applying the result with
  `finish_background_scan`; explicit startup paths keep the synchronous
  `add_paths` so fixtures are in the library on the first frame. Options
  folder adds (`add_music_paths`) now use `begin_library_scan` (library-only,
  matching Tauri's `add_library_paths`) + `run_add_paths_scan` +
  `finish_add_paths_scan` on a `momsory-add-scan` thread instead of blocking
  `add_paths`. While `state.scanning` a full-width
  banner below the titlebar shows `음악을 불러오는 중… N / total곡 (P%)`, a
  progress bar and `스캔 취소` (sets the worker's shared `AtomicBool`; the
  scan stops at the next file boundary and keeps partial tracks). Completion
  notices: `음악을 불러왔습니다: N곡 (+a -r ~u)`, `스캔 취소됨: N/M곡 불러옴
  (+a -r ~u)`, `음악 폴더 추가: N곡 불러옴` / `라이브러리에 추가: N곡 불러옴`
  / `재생목록에 추가: N곡 불러옴` (and `… 취소: N곡 불러옴`); folder-watcher
  batches are held while a scan runs and flushed
  afterwards, and a rare thread-spawn failure falls back to a synchronous
  scan on the calling thread. Unit test drives both workers against a real
  temporary library/config (progress edges `0/1` → `1/1`, finish applies the
  track, a library-only scan registers a second source without touching the
  queue, a playlist-only scan appends to the queue without registering a
  source). GUI verified
  with a 3000-file WAV fixture: the window appeared 0.7–1.2 s after launch
  while scanning and showed `음악을 불러오는 중… 337 / 3000곡 (11%)` with the
  progress bar and `스캔 취소`; the full run ended with 3000곡 in library +
  playlist, banner gone and `음악을 불러왔습니다: 3000곡 (+3000 -0 ~0)`; a
  second run cancelled at ~1 s kept 1952 partial tracks (`스캔 취소됨:
  1952/3000곡 불러옴 (+1952 -0 ~0)`)
- **OS file drag & drop** (GPUI `ExternalPaths`): folders/files dropped on the
  library sidebar are added to the library only (`begin_library_scan`), drops
  on the playlist panel are added to the queue only (`begin_playlist_scan`),
  both through the background add-scan worker (`라이브러리에 추가: N곡
  불러옴` / `재생목록에 추가: N곡 불러옴`); a drop anywhere else shows the web
  hint `음악 폴더/파일은 라이브러리 창 또는 재생목록 창 위에 놓아주세요`.
  While an OS drag hovers, `on_drag_move::<ExternalPaths>` tracks the hovered
  pane (root listener derives it from the sidebar/playlist bounds, each pane
  listener also claims the target when hovered) and a purely visual
  full-window overlay shows the web `App.svelte` drop-box texts
  (`라이브러리에만 추가` / `재생목록에만 추가` / `놓을 위치를 선택하세요` with
  their descriptions), cleared when the drag ends (`cx.has_active_drag()` in
  the tick). Internal library/queue drags use separate types and are
  unaffected. Unit tests cover the hit-testing (`drop_target_in_rects`,
  library precedence, missing playlist pane), the overlay texts and the
  library-only / playlist-only scan targets; an OS Explorer drag was not
  driven under GUI automation (routing uses GPUI's `ExternalPaths`
  `on_drop`/`on_drag_move`).
- **Options dialog** (sidebar `Options`, or any skin button with
  `ui.openOptions`, e.g. Modern's gear): scrollable modal with
  - **음악 폴더**: library/source counts, path input + `경로 추가`
    (background `begin_library_scan` + `run_add_paths_scan`, see Background
    library scans above; library-only, rescans and refreshes the library), source rows with
    remove (`remove_source`), and a two-step `모두 제거` (`remove_all_sources`)
  - **환경 설정**: switches for 종료 시 트레이 (`set_close_to_tray` — now also
    creates/removes the Win32 tray icon live and switches title-bar close
    between hide-to-tray and exit),
    삭제 시 확인 (`set_confirm_delete`), 삭제 시 휴지통 (`set_delete_to_trash`),
    폴더 변경 감시 (`set_watch_folders` — drives the live folder watcher
    above), **Windows 시작 시 자동 실행**
    (HKCU `Run` value `com.momsory.gpui` pointing at `"<exe>" --hidden`,
    written/removed with `reg.exe` — the Tauri app's own
    `com.momsory.desktop` value is never touched; state is queried from the OS
    when the app starts; `--hidden` starts minimized to the tray when
    close-to-tray is on and shows normally otherwise) and **휴대용
    저장소** (`set_portable_storage`: copies `settings.json` +
    `library-index.sqlite3` next to the executable, shows the live storage
    folder, and removes the exe-folder copies when switched off; `main.rs`
    resolves `MOMSORY_GPUI_CONFIG` → `<exe dir>/settings.json` (portable) →
    `%LOCALAPPDATA%\momsory-gpui\settings.json`, keeping user skins in the
    app-data folder)
  - **화면 설정** (`AppCore::set_appearance`): two cards (라이브러리 /
    재생목록) with `−/+` steppers for 썸네일 크기 (60–160%, step 5), 앨범 제목
    크기 (10–24 px, step 0.5) and 노래 목록 크기 (9–22 px, step 0.5), plus
    8 color swatches and a **custom hex input** (`#RGB`/`#RRGGBB`, with or
    without `#`, Enter or `적용`; normalized to lowercase `#rrggbb`; invalid
    input shows an error banner and leaves the setting unchanged) for both
    제목 색 and 곡 목록 색, with a live preview dot; inputs are re-seeded from
    the saved colors on open/restart and after swatch clicks or `기본값` reset.
    The values apply live to all library and playlist views: list rows/folder
    labels use the title/track sizes + colors, grid tiles and thumbnail cards
    scale with the thumbnail percentage, playlist gallery/masonry column
    counts and card widths follow the playlist thumbnail scale
  - **스킨**: every skin from `AppCore` with click-to-apply (`set_skin` +
    renderer reload), 내장/사용자 badge, two-step 사용자 스킨 삭제
    (`delete_user_skin`), and `Skin Maker 열기`
  - **플러그인 · 테마**: shortcuts to Plugin Market / Theme Gallery
  - All changes persist immediately to the prototype `settings.json` and are
    restored on restart
- **Win32 tray icon, close-to-tray and single instance** (`src/tray.rs`,
  `src/single_instance.rs`, wired in `src/ui.rs` + `src/main.rs`):
  - **Tray icon**: when `closeToTray` is on (default from `AppCore`) a
    dedicated `momsory-tray` thread registers the `MomsoryGpuiTrayWindow`
    window class, creates a hidden top-level message window and adds the icon
    with `Shell_NotifyIconW(NIM_ADD)`. The icon is a 32×32 programmatically
    painted amber rounded badge with a dark music note (premultiplied BGRA
    DIB → `CreateDIBSection` → `CreateIconIndirect`, no icon resource).
    `TaskbarCreated` re-adds the icon after an Explorer restart. Left
    click/double click queues `Show`; right click opens a `TrackPopupMenu`
    with `momsory 열기` (default), `재생 / 일시정지`, `다음 곡`, `이전 곡`,
    `종료`; `WM_COMMAND` menu ids are accepted too. The GPUI 30 Hz tick drains
    the action queue (`Show` → `ShowWindowAsync` + `BringWindowToTop` +
    `SetForegroundWindow`; play/pause & next/prev call the same handlers as
    the player buttons; `종료` sets the quitting flag and calls `cx.quit()`).
    The hover tooltip follows the player (`momsory — 재생 중: Title — Artist`,
    `일시정지`, `정지`, or plain `momsory` when nothing is loaded) and is pushed
    with `Shell_NotifyIconW(NIM_MODIFY)` only when it changes (truncated to the
    127 UTF-16 unit shell limit). The first close-to-tray hide of a run also
    queues one informational balloon (`NIF_INFO`/`NIIF_INFO`:
    `momsory — 트레이에서 실행 중입니다 — 아이콘을 클릭해 다시 열기`), applied
    through the same `WM_TRAY_UPDATE` → `NIM_MODIFY` path on the tray thread.
  - **Close to tray**: `window.on_window_should_close` returns `false` and
    hides the HWND (`ShowWindowAsync(SW_HIDE)`) while `closeToTray` is on and
    the tray icon is active, so the title-bar X leaves the app running in the
    tray; with the option off the tray icon is removed (`TrayHandle::drop`
    posts `WM_CLOSE`, joins the message-loop thread, `NIM_DELETE` +
    `DestroyIcon`) and closing exits normally. Turning the option off in
    Options removes the icon immediately; turning it on starts it.
  - **Single instance**: each config folder owns a Win32 named mutex
    `Local\momsory-gpui-<fnv1a64(normalized config dir)>` (so different
    portable/test profiles can coexist) acquired before `AppCore` is created.
    The first instance writes `{"pid":…,"hwnd":…}` to
    `<config dir>/gpui-instance.lock` once its window exists and removes it
    on exit. A second launch with the same config folder reads that file
    (waiting up to 2.5 s for the first window to appear, falling back to an
    `EnumWindows` search by pid), restores/shows and foregrounds the existing
    window and exits with code 0 without creating a window or opening the
    library index. The OS releases the mutex on crash, so a stale lock file
    never blocks the next launch.
  - Verified via Win32 automation: tray window present, `WM_CLOSE` hides and
    keeps the process alive, tray left-click callback shows/foregrounds it,
    tray menu toggle starts playback, a second process exits 0 and
    foregrounds the hidden first window, tray `종료` exits and removes the
    lock file + tray window; with `closeToTray=false` no tray window exists
    and closing exits; `--hidden` launches hidden with the tray available
  - Not covered yet: tray has no context-menu check marks for the current
    play state, the balloon is shown only for the first hide (Windows may
    silence notifications via Focus Assist / notification settings), and the
    single-instance mutex is per config folder rather than per user session
- **Native dialogs and update check** (`updater.rs`, `file_dialog.rs` + GPUI
  platform prompts):
  - **Filtered file dialogs (`file_dialog.rs`)**: `IFileOpenDialog` /
    `IFileSaveDialog` with real file-type combo filters (`SetFileTypes`,
    `FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST` for open,
    `… | FOS_OVERWRITEPROMPT` for save, optional `FOS_ALLOWMULTISELECT`,
    `SetFolder` initial directory, `SetFileName` suggestion,
    `SetDefaultExtension`; `ERROR_CANCELLED` → `Ok(None)`). The modal dialog
    runs on its own STA COM thread owned by the window and the result slot is
    polled by a GPUI task every 50 ms (`MomsoryApp::run_file_dialog`), so the
    UI thread keeps pumping messages like GPUI's own platform dialogs.
    Filters: `THEME_JSON_FILTERS` (`Momsory / JSON 테마 (*.json)`),
    `SKIN_IMAGE_FILTERS` (`이미지 (*.svg;*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp)`
    plus per-format entries) and `M3U_FILTERS` (`M3U 재생목록
    (*.m3u;*.m3u8)`). Verified with real OS dialogs: **파일 가져오기** opened
    `테마 JSON 파일 열기` in `<config>/themes` showing only `demo-theme.json`
    (`notes.txt` filtered out) with the combo on `Momsory / JSON 테마
    (*.json)`; typing `demo-theme.json` + Enter imported and Try-on'd
    `Demo Theme (demo-theme-2)`; **JSON 저장** opened `테마 JSON 파일 저장`
    with `demo-theme-2.json` prefilled and the same filter, typing a full path
    wrote `exported.json` (`테마 JSON 파일 저장: …`); Skin Maker
    `파일 선택…` opened `교체할 이미지 파일 선택` with the `이미지
    (*.svg;*.png;…` combo (folders only in 문서) and Esc cancelled without
    touching the draft
  - **음악 폴더** in Options has a `폴더 선택…` button that opens GPUI's
    native folder picker (`prompt_for_paths` with `directories: true,
    multiple: true` → Windows `IFileOpenDialog` owned by the window) and adds
    every picked folder through the same `AppCore::add_paths` path as the
    text input (clears the input, refreshes library/sources, toast
    `음악 폴더 추가: N곡 불러옴`).
  - **Skin Maker** `리소스 추가` and `리소스 교체 (로컬 이미지 파일)` each have a
    `파일 선택…` button (the filtered image dialog above) that fills the
    existing path input and immediately runs the same add/replace logic (no
    new code path for validation or undo).
  - **Queue M3U menu**: `저장 위치…` opens the filtered M3U save dialog
    (suggested `momsory.m3u` in the current folder, default extension `m3u`)
    and exports there; `파일 찾기…` opens the filtered `.m3u`/`.m3u8` open
    dialog and imports the chosen file. The editable path input and quick
    `M3U 저장`/`M3U 열기` buttons remain.
  - **Options → 업데이트**: `업데이트 확인` fetches the Tauri static updater
    manifest (same default
    `https://github.com/zagk/momsory/releases/latest/download/latest.json`;
    `MOMSORY_UPDATER_ENDPOINT` overrides with a comma-separated list like the
    Tauri plugin) on the background executor via WinHTTP (128 KiB cap),
    validates `version` / platform entry / installer URL, compares versions
    numerically (`0.1.10` > `0.1.9`, leading `v`, `-pre` ignored) with
    `CARGO_PKG_VERSION` and shows either `최신 버전을 사용 중입니다: vX`, the
    new version + `notes` + `pub_date`, or a red error row.
  - **Updater install flow (prototype)**: when an update is found the section
    shows `다운로드 & 검증` (background executor; WinHTTP streaming download
    to `<temp>/momsory-gpui-update/v<version>/<installer>.exe` with a `.part`
    file, 256 MiB cap, redirects followed, live `다운로드 중… X / Y (N%)`
    progress mirrored to the UI every tick) and `브라우저에서 열기`
    (`ShellExecuteW`, http/https only). The manifest `signature` and the
    embedded Tauri `pubkey` (same values as `src-tauri/tauri.conf.json`;
    `MOMSORY_UPDATER_PUBKEY` overrides the key for local testing) are
    base64-wrapped minisign documents: the installer bytes are verified with
    `minisign-verify` (Ed25519 / pre-hashed, legacy accepted, like
    `tauri-plugin-updater`). After the signature check the signature's trusted
    comment is inspected for the Tauri CLI's tab-separated `version:` field
    (`timestamp:…\tfile:…\tversion:1.2.3`): when present it must equal the
    manifest version (leading `v` ignored, mismatch →
    `서명된 버전(…)이 매니페스트 버전(…)과 다릅니다`); older signatures without
    the field are accepted by default and rejected when
    `MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION=1|true|yes`, mirroring Tauri's
    `require_signed_version` option. A bad/missing signature deletes the `.part` file,
    shows `업데이트 설치 준비 실패: …` and offers `다시 다운로드`; success
    moves the file into place and shows `minisign 서명 검증 완료 · vX · size ·
    path` with a `설치 시작` button. `설치 시작` spawns the verified installer
    detached with `/P /UPDATE` (passive NSIS + update mode, mirroring Tauri),
    sets the quitting flag and exits the app. Signed-version binding in the
    trusted comment is checked (see above). **Real NSIS E2E (v0.1.5)**: the
    released v0.1.4 installer was installed silently (`/S /D=<temp dir>`, exit
    0; exe/`DisplayVersion` 0.1.4, install dir in `HKCU\Software\momsory\momsory`,
    uninstall key, Start Menu + Desktop shortcuts), then the released v0.1.5
    installer was launched with the updater's exact `/P /UPDATE` arguments
    (passive + update mode, no `/D`): exit 0, the previous registry install
    dir was updated in place to exe/`DisplayVersion` 0.1.5 (exe hash changed),
    shortcuts were preserved, and `uninstall.exe /S` removed the directory,
    uninstall registry key and shortcuts (`HKCU\Software\momsory` left behind
    by NSIS was removed manually); `%APPDATA%\com.momsory.desktop\settings.json`
    stayed byte-identical (SHA-256 `592A…E90B`). The real v0.1.5 `latest.json`
    signature also verified with the embedded updater key and version binding
    (0.1.5 accepted, 0.1.6 rejected). **GUI-driven GPUI E2E**: the v0.1.4 GPUI
    build (Options → scrolled to 업데이트) checked the live GitHub release
    (`새 버전 v0.1.5 사용 가능 (현재 v0.1.4)`), `다운로드 & 검증` fetched
    `latest.json` + the 12.51 MiB installer from GitHub Releases and verified
    them with the embedded key (`minisign 서명 검증 완료 · v0.1.5 · 12.51 MiB`),
    and clicking `설치 시작` exited GPUI with code 0 while the spawned
    `/P /UPDATE` installer updated the temp v0.1.4 install in place to 0.1.5
    (exe + `DisplayVersion` 0.1.5, install path preserved); cleanup uninstall
    removed the temp install and registry key, and the real app-data settings
    stayed byte-identical. **v0.1.6 release (2026-12-30, tag `v0.1.6` = commit
    `fdea50f`)**: Release workflow run `52669383772` succeeded (20m25s) and
    published `latest.json` (1,540B, `pub_date` 2026-12-30T03:35:08Z),
    `momsory_0.1.6_x64-setup.exe` (13,143,677B ≈ 12.53 MiB), `.exe.sig`
    (436B) and `momsory_0.1.6_portable_x64.zip` (16,968,882B ≈ 16.18 MiB;
    `momsory.exe` 39,672,320B with FileVersion/ProductVersion `0.1.6`, default
    `settings.json` `{\n}\n`, `README.txt`, `skins/README.txt`,
    `plugins/README.txt`). `latest.json`'s signature equals `.exe.sig`, passes
    `verify_update_signature` with the embedded updater key and strict
    signed-version binding for `0.1.6` (rejected for `0.1.7`), and
    `releases/latest/download/latest.json` serves the identical manifest. The
    portable zip was extracted and launched: the `momsory` window opened, the
    extraction folder became the portable data source (`settings.json`
    populated in place, `library-index.sqlite3` 12,288B created next to the
    exe), and the real `%APPDATA%\com.momsory.desktop\settings.json` stayed
    untouched (SHA-256 `592A…E90B`); the extraction folder was removed after
    closing. `cargo test --workspace` passed 315 tests at the tag commit.
    **v0.1.7 release (2026-12-30, tag `v0.1.7` = commit `b3a1e46`)**: the first
    release built from the native GPUI app. Release workflow run `52686212599`
    succeeded (23m45s): `cargo build --release -p momsory-gpui` (with
    `build.rs` embedding `src-tauri/icons/icon.ico` and a VERSIONINFO resource
    generated from the workspace version) → `scripts/package-portable-gpui.ps1`
    → NSIS (`scripts/build-gpui-installer.ps1` + `scripts/gpui-installer.nsi`)
    → `tauri signer sign --app-version 0.1.7` → `scripts/make-latest-json.ps1`
    → `gh release create`. Assets: `latest.json` 1,679B (`pub_date`
    2026-12-30T05:44:55Z), `momsory_0.1.7_x64-setup.exe` 20,578,713B
    (≈19.63 MiB; ProductVersion `0.1.7`, SHA-256
    `49089ddadba92d391a703da5b23e58b787b9acf4a6f395bc3416180c9a713207`),
    `.exe.sig` 436B and `momsory_0.1.7_portable_x64.zip` 28,600,299B
    (≈27.27 MiB; `momsory-gpui.exe` 72,524,800B with 0.1.7 version resource,
    `settings.json` `{\n}\n`, `README.txt`). The live
    `releases/latest/download/latest.json` returns the identical manifest
    (`version: 0.1.7`, URL `…/download/v0.1.7/momsory_0.1.7_x64-setup.exe`),
    its signature equals `.exe.sig` and passes `verify_update_signature` with
    the embedded `DEFAULT_PUBKEY_B64` and strict signed-version binding for
    `0.1.7` (rejected for `0.1.8`, strict and non-strict). Downloaded release
    assets were exercised: the installer installed silently to a temp dir
    (`/S /D=…`, exe/uninstaller/registry entries/Start Menu + Desktop
    shortcuts, HKCU `momsory-gpui` Version `0.1.7`), the installed exe launched
    (`momsory` window, non-portable data in an isolated `LOCALAPPDATA`), the
    uninstaller removed files, shortcuts and registry keys, and the portable zip
    launched in portable mode (`library-index.sqlite3`, populated `settings.json`
    and `themes/` next to the exe, no `LOCALAPPDATA` settings). The installer
    script itself was also verified locally for `/S /UPDATE` (silent, no
    relaunch, in-place via the registered `InstallDir`) and `/P /UPDATE`
    (passive update across a 0.1.6 → 0.1.7 installer with shortcut preservation
    and app relaunch) with isolated `LOCALAPPDATA`; the real user data folder
    stayed untouched. `cargo test --workspace` passed 319 tests at the tag
    commit. Packaging commands: local release builds use
    `scripts/build-gpui-installer.ps1` + `scripts/package-portable-gpui.ps1`
    (`makensis.exe` from PATH, `%LOCALAPPDATA%\tauri\NSIS-*`, or Program Files
    NSIS; CI installs NSIS with Chocolatey when missing).
  - **Resumable downloads**: the `.part` file is kept together with a
    `.<installer>.part.json` marker naming its source URL. When a transfer is
    interrupted (connection error, early EOF before `Content-Length`, or the
    server returning 5xx), the next `다시 다운로드` sends
    `Range: bytes=<part size>-`: a matching `206 Partial Content` /
    `Content-Range` appends to the `.part` file (progress starts at the
    already-downloaded offset), a `200 OK` from a server that ignores Range
    restarts from zero, and `416`, a mismatched Content-Range start, size-cap
    or disk errors discard the partial file. A leftover for a different URL is
    never resumed, and a resumed file that fails SHA/signature verification
    is deleted so the next attempt starts fresh. Verified with a local server
    that cuts the first response after 2 of 4 bytes (`.part` = `te`, error
    mentions continuing), resumes with `Range: bytes=2-` → `206` + `st`, then
    passes signature verification; plus ignored-Range (200) and changed-URL
    cases; unit tests cover `Content-Range` parsing.
  - Verified with Win32 automation: folder picker opens, Esc cancels cleanly,
    pasting `music-extra` + Enter twice adds the folder (6 tracks / 2 sources,
    new sidebar folder); update check against a local manifest server shows
    `새 버전 v99.0.0 사용 가능 (현재 v0.1.4)` with notes and the action
    buttons; malformed manifests show an error row without crashing; the
    download button shows `받는 중…` + `다운로드 중… 0 B` while a delayed
    server response is in flight, then `설치 시작` + `minisign 서명 검증 완료`
    for a correctly signed file; a tampered installer is rejected with
    `업데이트 서명 검증 실패: The signature verification failed` and leaves no
    file behind (unit tests cover the minisign vector, streaming byte cap and
    `/P /UPDATE` command args)
- **SMTC (Windows OS media controls)** (`src/smtc.rs`, ported from
  `src-tauri/src/smtc.rs`): the GPUI window registers a
  `SystemMediaTransportControls` session through WinRT
  (`ISystemMediaTransportControlsInterop::GetForWindow(hwnd)` using the same
  `windows` 0.62 features as `src-tauri`). The tick pushes track metadata
  (title/artist/album), artwork (folder cover when present, otherwise the
  bundled app icon written to `<temp>/momsory-gpui-smtc-cover.png`; streams
  are cached by cover identity path+mtime+size so tracks sharing a folder
  cover do not reload), enabled transport buttons (play/pause/stop/next/
  previous/seek based on status, queue length and repeat mode), playback
  status and timeline position. Pushes happen when status/track/repeat/queue
  or the displayed second change (≈1 Hz while playing). OS/media-key events
  (`ButtonPressed`, `PlaybackPositionChangeRequested`) are queued as
  `SmtcAction`s and applied on the GPUI tick: play (resume only when not
  already playing), pause (only when playing), stop, next/previous,
  fast-forward/rewind (±10 s) and absolute seek (clamped to the track
  duration). Verified by launch/play/pause logs: session created, button
  states pushed (`play=1 pause=0 stop=0 …` → `play=0 pause=1 stop=1 …`),
  fallback cover loaded and track changes (`01 - One` → `02 - Two`) pushed;
  unit tests cover button state, WinRT verbatim-path stripping, thumbnail
  identity, and the fallback cover temp file (`fallback_cover_is_written_and_
  removed_only_when_ours`: written from the bundled icon, a different file at
  the same path is left alone, the icon is removed on exit and a second remove
  is a no-op). `remove_fallback_cover()` runs in `quit_app` and in
  `on_window_should_close` when closing really exits (not close-to-tray), so
  `%TEMP%` no longer keeps `momsory-gpui-smtc-cover.png` behind; verified with
  a no-capture GUI smoke (`{"closeToTray":false}` fixture): cover present while
  running, WM_CLOSE exited naturally and the file was gone. Note: the session's WinRT event handlers can only be triggered by
  the OS (media keys / overlay), so the action-queue → `AppCore` side is
  covered by code review/compile rather than automated key injection.
- Glint-style market surfaces:
  - **Theme Gallery**: `themes/*.json` files (5 embedded built-ins, embedded with
    `include_str!`) plus user themes in `<config dir>/themes/*.json` or as
    bundle folders `<config dir>/themes/<id>/theme.json` (both reloaded from
    the gallery, "테마 새로고침"; `<id>.json` wins when both exist for the same
    id, oversized `theme.json` is skipped with a warning). Live **Try on** /
    **Keep it** / **Take it off** flow; kept theme persists in
    `<config dir>/gpui-state.json` (`activeTheme`) and is restored on restart.
    Applying a theme recolors both the custom UI and `gpui-kit` semantic
    colors and applies its optional **font tokens** (`fonts.ui` → root UI font
    + `gpui-kit` `font_family`, `fonts.mono` → mono labels + `mono_font_family`;
    defaults: `Segoe UI` for the app chrome / `.SystemUIFont` for gpui-kit and
    `Cascadia Mono` for mono). Each token is a family name or a **fallback
    stack** of 1–4 names: the first family the machine can resolve (installed
    system font or bundled theme font) becomes the primary; later entries are
    used when earlier ones are missing, and when nothing is available the
    default is used. On Windows the remaining stack entries also become
    per-glyph fallbacks: `palette_ui_font` / `palette_mono_font` build a GPUI
    `Font` whose `fallbacks` is a `FontFallbacks` list (DirectWrite
    `SetFontFallback` mappings), applied on the root element and on all 78
    mono labels, so glyphs missing from the resolved primary render with the
    next **installed** family of the stack before DirectWrite's system
    fallback (bundled or uninstalled fallback names are skipped by
    DirectWrite; `gpui-kit` widgets inherit the root font/fallback unless they
    construct their own). Verified in the GUI with bundled Abel as primary and
    `Batang` vs `Malgun Gothic` as the second entry: Latin text stayed in Abel
    while Korean UI text rendered serif in Batang vs sans-serif in Malgun
    Gothic. Unit test covers the fallback list (primary skipped
    case-insensitively, order kept, empty/primary-only lists produce none).
    **Font bundles**: `<config dir>/themes/<id>/fonts/*.ttf` /
    `*.otf` / `*.woff2` / `*.woff` (also for the `<id>/theme.json` folder
    layout; ≤ 8 files, ≤ 8 MiB each, ≤ 16 MiB total) are registered with
    GPUI's text system (`TextSystem::add_fonts`, one file per call) when
    themes load, so a theme can name fonts that are not installed
    system-wide. TTF/OTF bytes pass through; WOFF2 (`wOF2`) is decoded with
    `woff2-rs` (limits: input/intermediate/decoded ≤ 32 MiB) and WOFF 1.0
    (`wOFF`) is rebuilt into an SFNT by `font_bundles::decode_woff` (zlib
    tables via `flate2`, sorted tables, recomputed `head.checkSumAdjustment`)
    right before `add_fonts`, so the file on disk stays compressed and a
    remote `sha256` matches the downloaded file; TTC/OTC collections are
    rejected. Theme cards show `· 번들 폰트 N개` when registered bundle fonts
    exist; a broken bundle, an undecodable WOFF/WOFF2 or a rejected font
    becomes a theme warning (footer) and never blocks other themes/fonts;
    deleting a user theme removes its JSON and its `<id>/` bundle folder.
    Verified in the GUI with `tests/fixtures/fonts/` (Abel, SIL OFL):
    `WOFF2 Abel` (`Abel-Regular.woff2`) and `WOFF1 Source`
    (`SourceCodePro-Regular.woff`, WOFF 1.0 built from the OTF) each showed
    `· 번들 폰트 1개`, and Try on re-rendered the whole window in Abel /
    Source Code Pro; a corrupt `Broken.woff2` card got no badge and the
    footer reported `테마 8개 · 경고 1개: 테마 'woff-broken' 번들 폰트
    Broken.woff2 등록 실패: 지원하지 않는 WOFF2 형식입니다`.
    A theme needs only `bg`, `panel`, `text`, `accent` — the remaining
    10 colors (panelAlt, border, muted, accentAlt, control, …) are derived and
    mixed automatically (`ember-slate.json` exercises this). Extra gallery
    tools:
    - **Mix & Match** panel: pick a Base and Accent theme (`◀`/`▶` cyclers)
      and a 10–90% blend ratio (`−`/`+`, default 50%), then **Mix Try on**
      blends every color slot live (UI + `gpui-kit`), shows a `MIX · TRY ON`
      preview card and lets **Keep it** write the mixed theme as a real user
      JSON (`themes/mix-<base>-<accent>.json`) and save it as active, or
      **Take it off** to discard it. Blended palettes are contrast-repaired
      (`palette::ensure_legible`) so mixing dark, light or hybrid themes keeps
      surfaces in the background's polarity and text/muted/dim readable
      (e.g. `Midnight Studio × Odyssey Paper` at 50%). A **파츠별 소스** row
      adds per-part sources (`MixParts`): **배경·표면** (bg/panel/panelAlt/
      border/control/coverBg), **텍스트** (text/muted/dim/onControl),
      **포인트** (accent/accentAlt/glow) and **폰트** (fonts.ui/fonts.mono)
      each have `Mix` (use the ratio) / `Base` / `Accent` chips (`폰트` has
      only `Base` / `Accent` because fonts are never blended: `Base` = Base
      theme fonts, `Accent` = Accent theme fonts; a stored `Blend`/`Base`
      both select Base); changing a chip while Try-on is active
      recomputes the mix immediately (`mix_palettes_with_parts`). Part mixes
      keep the chosen surfaces verbatim and only repair the text ramp/accent
      contrast against the resulting panel (`ensure_text_legible`), set
      `mode` from the accent surfaces, and record the selection in the
      description (`… · 파츠: 표면 Accent · 텍스트 Base · 포인트 Base`, plus
      `· 폰트 Accent` when fonts come from the Accent theme) and the `parts`
      tag in the saved theme (verified with `Font Base` = Georgia/Consolas and
      `Font Accent` = Comic Sans MS/Courier New: Try on switched the whole
      window to Georgia; `Mix` + `폰트 Accent` switched to Comic Sans MS /
      Courier New and `Keep it` saved `mix-font-base-font-accent.json` with
      `fonts: {"ui":"Comic Sans MS","mono":"Courier New"}`, tags
      `["mix","parts"]` and `… · 폰트 Accent` in `about`). A **크기**
      (`sizes`) control mixes the typography scale (`style.textScale`): `Mix`
      interpolates the two themes' scales numerically with the blend ratio,
      while `Base` / `Accent` pin that theme's scale verbatim (the result is
      clamped to 0.85–1.2); a pinned choice is recorded in the description
      (`… · 크기 Accent`) and the scale is exported as `style.textScale` when
      non-default. GUI verified with Base `Midnight Studio` (1.0×) × Accent
      `Large Type` (1.2× fixture theme): `Mix Try on` at 50% rendered 1.1×
      type with `크기 Mix` active; clicking `크기 Accent` switched the whole
      window to 1.2×, `크기 Base` back to 1.0×, and selecting `크기 Mix` then
      `Keep it` saved `mix-midnight-studio-large-type.json` with
      `"style":{"corners":"default","textScale":1.1}`, `about` `Midnight
      Studio × Large Type · 50% Large Type`, tags `["mix"]` and
      `activeTheme: "mix-midnight-studio-large-type"`
    - **단일 색상 덮어쓰기** row in the Mix panel: a slot cycler over all 14
      theme color keys (`bg`, `panel`, `panelAlt`, `border`, `borderSoft`,
      `text`, `muted`, `dim`, `accent`, `accentAlt`, `control`, `onControl`,
      `coverBg`, `glow`), a hex input pre-filled with the slot's current
      color (override or blended value, `자동 #rrggbb` / `덮어씀 #rrggbb`
      badge) and `색상 적용` / `해제` buttons (Enter also applies). Applying a
      `#rgb`/`#rrggbb` color (at most one leading `#`; `normalize_hex_input`
      rejects `##fff`/`##aabbcc`, covered in
      `track_menu_helpers_clamp_format_and_presets`) stores it in `MixOverrides` and immediately
      (re)starts the Mix preview, so the override is live; `mix_palettes_custom`
      applies overrides after the part blend and its contrast repair (the
      picked color is kept verbatim), records them in the description
      (`… · 덮어쓰기: panelAlt #ff00aa`) and adds the `override` tag. `Keep it`
      saves the overridden colors in the user theme JSON (verified: saved
      `mix-midnight-studio-odyssey-paper.json` with `panelAlt: "#ff00aa"`,
      tags `["mix","override"]`, persisted `activeTheme`); `해제` removes the
      slot override and re-blends. Invalid hex input shows a notice and
      changes nothing
    - **JSON** button on every card copies that theme as portable Glint-style
      JSON (all 14 colors) to the clipboard; header **파일 가져오기** opens the
      filtered native file picker (`*.json`), reads the chosen file and runs
      the exact same import/validation path; **JSON 저장** opens the filtered
      native save dialog (suggested `<theme-id>.json` via
      `export_theme_suggestion`, or `<theme-id>-export.json` when the active id
      is a built-in or owns a bundle folder `<id>/theme.json`, since the
      default themes-folder path would otherwise be skipped as a built-in
      duplicate with a warning or shadow the bundle folder; `.json` appended
      when missing; unit test
      `export_theme_suggestion_avoids_builtin_and_bundle_folder_ids`) and writes
      the currently shown theme — including a Mix Try-on preview — as theme
      JSON (verified: exported `midnight-studio` JSON with 14 colors, file
      import created `file-imported-theme.json` and started Try on);
      **JSON 가져오기** in the header validates the clipboard JSON (schema,
      kebab file id from the name with `-2`, `-3`… dedupe, or
      `imported-theme` fallback for non-ASCII names; an existing bundle folder
      `<id>/theme.json` also reserves its id — since `<id>.json` wins over the
      folder when loading, importing a same-named theme picks `<id>-2` instead
      of shadowing and hiding the bundle, covered by
      `mix_and_export_import_helpers_roundtrip`),
      writes it to `<config dir>/themes/<id>.json` and starts a Try on; a
      leading UTF-8 BOM (Notepad/PowerShell-saved files) is stripped before
      parsing by `palette::strip_bom`, so BOM-prefixed theme files load, import
      and VS Code/Windows Terminal conversions work, and the imported copy is
      written without a BOM; the same BOM tolerance applies to remote
      Theme import sources over `MAX_THEME_IMPORT_BYTES` (1 MiB) are rejected
      before parsing (`테마 JSON이 너무 큽니다 (N바이트 > 최대 1024 KiB)`), and
      picked files are size-checked via metadata before being read on the UI
      thread (`테마 파일이 너무 큽니다 …`; unit test
      `oversized_theme_import_sources_are_rejected` covers cap + 1 byte
      rejection with nothing written and a source of exactly the cap importing).
      The same BOM tolerance covers
      theme/plugin indexes, `gpui-state.json`, plugin storage files,
      `settings.json` itself (`AppCore` strips a leading BOM before parsing, so
      a hand-edited settings file no longer resets every setting to defaults),
      `skin.json` (`skin_core::parse_skin`) and `plugin.json`
      (`PluginManifest::parse`, so hand-edited user plugin manifests are still
      discovered); BOM-prefixed plugin JS entries also work because Boa treats
      U+FEFF as whitespace (covered by `page_worker_accepts_a_bom_prefixed_script`
      and `worker_accepts_a_bom_prefixed_script`); unit tests
      `bom_prefixed_theme_files_and_imports_are_accepted`,
      `bom_prefixed_settings_json_loads_instead_of_defaults` (app-core),
      `unknown_fields_and_bad_json_are_parse_errors` (skin-core, BOM modern
      template validates) and `builtin_manifest_is_valid` (plugin-host, BOM
      example manifest parses), plus cases in
      `parse_index_normalizes_entries_and_rejects_invalid_ones`,
      `parse_index_validates_ids_kinds_permissions_and_hashes`,
      `prototype_state_grid_mode_defaults_off_and_round_trips` and
      `plugin_storage_validation_enforces_object_depth_size_and_fallback`);
      invalid JSON shows the parse error and creates nothing. External palettes
      are accepted too and converted into Momsory theme JSON before saving:
      - **VS Code color themes** (`{ "name", "type", "colors": { ... } }`):
        `editor.background`/`editor.foreground` → bg/text,
        `sideBar.background` → panel, `editorGroupHeader.tabsBackground`/
        `editorWidget.background`/`input.background` → panelAlt,
        `focusBorder`/`button.background` → accent,
        `button.hoverBackground` → accentAlt, `input.background` → control,
        plus borders, `descriptionForeground` → muted, line-number colors →
        dim; `type` (light/dark/hc) or background luminance picks the mode and
        the remaining slots are derived by `parse_theme` (author `VS Code`,
        tag `vscode`)
      - **Windows Terminal color schemes** (`{ "name", "background",
        "foreground", "blue", … }`): bg/foreground map directly, surfaces and
        borders are blended from them, ANSI `blue` (then `cyan`, then
        `cursorColor`) becomes the accent and ANSI `purple`/`cyan` the accent
        alt; light/dark comes from background luminance (author
        `Windows Terminal`, tag `terminal`). Colors with alpha (`#rrggbbaa`)
        or `#rgb` shorthand are accepted, alpha is dropped. Other JSON shows a
        clear "지원하지 않는 테마 JSON" error.
    - **삭제** on user cards (built-ins have no delete button) is two-step:
      first click asks `삭제 확인`, second click removes the JSON file; deleting
      the active/kept theme falls back to the first theme and re-persists
      `activeTheme`. Leaving the view (sidebar nav, `돌아가기`/`닫기`, options
      shortcuts, opening a plugin page) disarms a pending confirmation via
      `set_view`, so the armed `삭제 확인` never survives navigating away and
      back; re-clicking the active nav item keeps it armed (unit test
      `leaving_a_view_disarms_pending_two_step_delete_confirms`).
  - **Plugin Market**: real local plugin catalog from `AppCore` with working
    enable/disable toggles and **DSP parameter controls**: when a DSP plugin is
    enabled its manifest parameters appear as `− value +` rows with the unit
    and range (`set_plugin_param`, persisted in `pluginParams`) plus a `↺`
    reset button (`default`); disabled DSP cards show a hint instead of the
    controls. User (non-built-in) cards in the local catalog also have a
    two-step `삭제` / `삭제 확인` button that removes the plugin folder and its
    state via `AppCore::remove_user_plugin` (leaving the view disarms the
    pending confirmation the same way as theme delete; the id's plugin page
    storage file, section overrides and gallery install record are removed
    too; verified with a manually
    installed `local-test` visualizer: armed label, second click deleted the
    folder). Visualizer toggles set the active visualizer and start the
    **native visualizer plugin host** (below). The former mock
    community-market cards are replaced by the **remote plugin market**
    section at the top of the page (below)
  - **Remote plugin market (published GitHub Pages index,
    `src/remote_plugins.rs` + `AppCore::install_user_plugin`/
    `remove_user_plugin`)**: the Plugin Market scroll area starts with a
    `원격 플러그인 마켓` section. The index URL comes from
    `MOMSORY_GPUI_PLUGIN_INDEX` (full URL of `index.json`, e.g.
    `http://127.0.0.1:8770/index.json`, for local testing) or the published
    `https://zagk.github.io/momsory-plugins/index.json` (repo
    `zagk/momsory-plugins`; `coral-rings` and `sunset-bars` visualizers,
    SHA-256 + minisign `signature` + root-signed publisher delegation).
    `원격 새로고침`
    fetches the index asynchronously with WinHTTP (256 KiB cap), validates it
    (version 1, plugin kebab ids, no built-in id collisions, no duplicates,
    version token, kind in `dsp`/`visualizer`/`action`/`vumeter`/`tool`, permission
    tokens `[a-z0-9-]{2,24}` max 8, 64-hex `sha256`, optional `signature` that
    must be base64 of a parseable minisign `.sig` text), and caches it at
    `<config>/plugin-gallery/index.json` keyed by URL (shown immediately on
    the next launch with a `캐시` badge; failed refreshes fall back to the
    cache with `오프라인 캐시 사용 · N개 플러그인`). Each card shows kind
    badge, name, version/id/author, description, **permission chips** (known
    tokens are labeled in Korean: 스펙트럼 / 로컬 저장소 / 재생 제어 / 파일 접근 /
    네트워크 / 오디오 처리, unknown tokens shown raw; `권한 없음` when empty)
    and `file`, with an install button whose label follows the installed user
    plugin version (`설치`, `업데이트` when the index version is newer via
    numeric version compare, `재설치` otherwise) plus `제거` once installed;
    entries with a minisign `signature` also show a `서명 있음` chip next to
    the permission chips. **Search / filter / paging** (`filter_remote_plugins`,
    `REMOTE_PAGE_SIZE = 9`): a row under the header holds the `원격 플러그인
    검색…` box (every whitespace-separated term must appear case-insensitively
    in id, name, author, kind, about or permissions — AND), kind chips
    `전체 / DSP / VIS / ACTION / VU / TOOL` (combined with the query) and the count
    (`N / M개 표시 · 전체 T개` while filtering, `T개 중 N개 표시` or `T개`
    otherwise); only one page of 9 cards is rendered with a
    `더 보기 (N개 남음)` button adding the next page, the page resets whenever
    the query or chip changes, and a filter with no matches shows
    `검색·필터와 일치하는 원격 플러그인이 없습니다 (전체 T개).` The same
    search / kind-chip / paging row exists for the remote theme gallery
    (`원격 테마 검색…`, `전체 / dark / light / system`, `filter_remote_themes`).
    **Sort** (`remote-plugins-sort` / `remote-themes-sort`): a pill after the
    chips cycles `기본 → 이름 → 작성자 → 기본` (accent border when not
    `기본`), resetting paging to one page; `sort_remote_plugins` /
    `sort_remote_themes` keep the index order for `기본` and otherwise compare
    name (or author, then name) case-insensitively with id tie-breaks, so
    sorting composes with the query/chips. Verified with a 3-item fixture
    (`Zeta Glow`/bob, `alpha dawn`/carol, `Midnight Bloom`/alice): themes in
    기본 order `Zeta Glow → alpha dawn → Midnight Bloom`, 이름 order
    `alpha dawn → Midnight Bloom → Zeta Glow`, 작성자 order `Midnight Bloom →
    Zeta Glow → alpha dawn`; plugins (`Zeta Vis`, `alpha DSP`, `Mid Fx`)
    기본 `Zeta Vis → alpha DSP → Mid Fx`, 이름 `alpha DSP → Mid Fx → Zeta
    Vis`, 작성자 `Mid Fx → Zeta Vis → alpha DSP`. Clicking install downloads
    the ZIP on the background
    executor (`받는 중…`, one install at a time; 8 MiB download cap), verifies
    `sha256` when listed (mismatch → `플러그인 ZIP 해시가 인덱스와 다릅니다…`)
    and the minisign `signature` when listed (base64-wrapped `.sig` over the
    raw ZIP bytes, verified with `minisign-verify` / `allow_legacy = true`;
    a `version:` field in the trusted comment must match the index `version`,
    else `서명된 플러그인 버전…이 인덱스 버전…과 다릅니다`). `plugin_trust()`
    resolves the trusted keys: `MOMSORY_GPUI_PLUGIN_PUBKEY` holds one base64
    `.pub` value or **several separated by commas/whitespace for key
    rotation** (unset/empty → the updater key `MOMSORY_UPDATER_PUBKEY` / the
    Tauri config pubkey); every key must decode to a valid minisign public
    key. The signature's key id (bytes 2..10 of the signature blob) selects
    the matching trusted key; an id matching no trusted key fails with
    `플러그인 서명 검증 실패: 서명 키 ID <ID>와 일치하는 신뢰 키가 없습니다…`.
    **Revocation**: `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` lists 16-hex key ids
    or base64 `.pub` values (comma/whitespace separated); revoked ids are
    removed from the trusted keys and any package signed by them is rejected
    with `플러그인 서명 키 <ID>가 폐기되었습니다 — 다른 키로 서명된 패키지를
    사용하세요`, even when the key is still listed or is the built-in
    default. **Index-carried revocation**: the index JSON may list
    `revokedKeys` (16-hex key ids in any case or base64 `.pub` values, at
    most 64); `parse_index` normalizes them to unique uppercase hex ids (the
    offline cache keeps the list) and `plugin_trust_with_revoked` merges them
    with the environment revocations before every package verification
    (`fetch_plugin_package` receives the loaded index's list), so a leaked
    key can be revoked by publishing a new index without an app update.
    **Plugin revocation and update tracking**: the index may carry `revoked`
    (optional, at most 256 kebab plugin ids, trimmed/lowercased, deduplicated,
    built-in ids rejected; older indexes without it stay valid). Revoked ids
    are hidden from the remote cards and the active count
    (`parse_index` keeps `revoked` separate from `plugins`, so an index may
    list both and the UI lets revocation win), and `install_remote_plugin`
    refuses to start a download for a revoked id
    (`철회된 플러그인은 설치할 수 없습니다: <id>`). Installed local copies are
    never deleted or disabled automatically: the Plugin Market shows `⚠
    철회된 플러그인: <ids> — 로컬 사본이 남아 있습니다. 설치된 플러그인
    카드에서 삭제하는 것을 권장합니다.` above the filters, the local catalog
    card carries a `철회됨` accent-alt chip, and when every listed entry is
    revoked the remote body reads `원격 인덱스의 모든 플러그인이 철회되었습니다
    (N개).`. Successful installs record the manifest version and the actual
    ZIP SHA-256 in `<config>/plugin-gallery/installed.json`
    (`{ "<id>": { "version", "sha256" } }`; atomic save, a missing or corrupt
    file reads as `{}`; removing the plugin forgets the record, and a marketplace
    refresh prunes records whose plugin folder (`plugins/<id>/plugin.json`) no
    longer exists via `prune_installed`, rewriting `installed.json` only when
    something was dropped). Remote cards
    compute `plugin_install_state` from the installed manifest version plus
    that record: a newer index version **or** a changed ZIP hash at the same
    version shows an `업데이트 가능` badge (accent-alt border) and an
    `업데이트` primary button; otherwise installed cards keep `설치됨` /
    `재설치`; a newer local manifest than the index never offers a downgrade,
    and a missing record or missing index hash falls back to version
    comparison only. Updating a plugin that is already running restarts it from
    the new files: `AppCore::install_user_plugin` takes `&mut self` and rebuilds
    the DSP chain when the plugin is enabled in `pluginsEnabled` (rebuild
    errors go to `state.error`; covered by app-core test
    `updating_an_enabled_dsp_plugin_rebuilds_the_dsp_chain` — valid update
    keeps `error` `None`, a corrupt replacement module surfaces the rebuild
    error immediately, and disabled plugins are not rebuilt until enabled), and
    the GPUI install handler drops the active visualizer / analog VU runtime
    (plus their failure markers) for that id so `sync_visualizer` reloads the
    new script / skin on the next tick. **Overwrite guard**: installing a remote
    plugin into a non-empty `<plugins>/<id>/` folder (or over a non-folder path
    at that location) without a gallery install record — a manually installed
    plugin folder, even a partial one without `plugin.json` — does not overwrite
    on the first click. The button arms `덮어쓰기 확인` with notice
    `같은 id의 로컬 플러그인이 이미 있습니다: <id> — 덮어쓰려면 '덮어쓰기 확인'을
    한 번 더 누르세요`, and a second click installs. `remote_overwrite_gate`
    implements the two-click state machine, and the install finish path
    re-checks `unmanaged_plugin_conflict` before calling
    `AppCore::install_user_plugin` (unless confirmed), so a folder that appears
    while the ZIP downloads is not replaced either. Gallery-managed plugins,
    absent folders and empty folders keep the `업데이트`/`재설치`/`설치` flow
    without a confirm; leaving the view (`set_view`), starting another install or
    completing a refresh clears the armed button. Entries that would hit an
    unmanaged local folder show a `로컬 파일 있음` badge on the card before any
    click: `PluginGalleryState::overwrite_conflicts` caches the ids (computed
    from `unmanaged_plugin_conflict`, never filesystem reads during render) and
    is refreshed at startup, after index refreshes and after install/removal.
    Unit tests `remote_overwrite_gate_arms_once_and_clears_on_proceed_or_switch`,
    `unmanaged_local_themes_and_plugins_are_detected` and
    `remote_conflict_sets_cover_only_unmanaged_local_copies` cover the gate,
    conflict checks and cached conflict sets.
    GUI-verified end-to-end with a local Node server
    (`http://127.0.0.1:8770/index.json`, fixture `Pulse Lines` visualizer
    ZIP): v1.0.0 refresh showed `Plugin Flow Fixture · 1개 플러그인` and the
    `Pulse Lines` card with `설치` → install wrote
    `plugins/pulse-lines/{plugin.json,main.js}` (manifest 1.0.0),
    `plugin-gallery/installed.json` `{ "pulse-lines": { "version": "1.0.0",
    "sha256": "afe9888c…" } }`, card badge `설치됨`, buttons `제거` /
    `재설치`, notice `원격 플러그인 설치됨: Pulse Lines v1.0.0 (visualizer) …`;
    serving v2.0.0 (new ZIP `e8390e36…`) and refreshing showed the
    `업데이트 가능` badge and `업데이트` button → clicking it rewrote the
    plugin files (manifest 2.0.0, `main.js` `// Pulse Lines fixture 2.0.0`),
    `installed.json` version `2.0.0` / sha `e8390e36…`, badge back to
    `설치됨`, notice `… v2.0.0 …`; serving `"revoked": ["pulse-lines"]` and
    refreshing hid the remote card (`0개`, `원격 인덱스의 모든 플러그인이
    철회되었습니다 (1개).`), kept the local plugin files and metadata, showed
    the `⚠ 철회된 플러그인: pulse-lines …` banner and the local catalog
    `철회됨` chip on the still-installed `Pulse Lines v2.0.0` card → `삭제` +
    `삭제 확인` removed `plugins/pulse-lines`, cleared the warning and left
    `installed.json` `{}`. Unit tests cover `revoked`
    normalization/dedupe/limits/invalid and built-in ids, installed metadata
    round-trip/corrupt fallback/forget semantics and update-state comparison
    (newer index, newer local, same version with same/changed/absent hash).
    **Per-publisher delegation**: the index may carry `delegations` (at most
    32 records `{ "publisher": "<kebab id>", "pubkey": "<base64 .pub>",
    "signature": "<base64 minisign .sig>" }`; pubkey/signature are
    canonicalized to single-line base64, duplicate publisher+key pairs and
    malformed values are rejected at parse time) and an entry may name
    `publisher` (must be declared by at least one delegation). Each delegation
    is a statement `momsory-plugin-publisher-v1:<publisher>:<base64 .pub>`
    (`delegation_message()`) signed by a **root-trusted key** (`minisign
    .sig`, same legacy `Ed` format). Before verifying an entry's package,
    `trust_for_publisher` checks every delegation for that publisher against
    the root trust (`fail closed`: revoked/unknown root signer or a bad
    signature rejects the install, even for unsigned entries) and adds the
    delegated keys to the root keys; delegated keys whose id is revoked stay
    out of the trust and a package signed by them reports
    `…서명 키 <ID>가 폐기되었습니다…`. Keys delegated to one publisher never
    verify another publisher's packages (`…일치하는 신뢰 키가 없습니다`), root
    keys can still sign for any publisher, and entries without `publisher`
    behave exactly as before. Cards show a `게시자 <id>` chip next to
    `서명 있음`; a publisher-signed install notice ends
    `· minisign 서명 검증됨 (게시자 <id> 위임 키)`. Verified in the GUI with a
    local Node fixture (root key + publisher keys A/B/C, index
    `delegations`: acme→A, acme→C, beta→B, `revokedKeys: [<C id>]`,
    `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE=1`): cards showed `게시자 acme` /
    `게시자 beta`, `Acme One` (signed by A) and `Beta Two` (signed by B)
    installed and created only `plugins/plug-acme` + `plugins/plug-beta`
    (notices `… · minisign 서명 검증됨 (게시자 acme 위임 키)` /
    `(게시자 beta 위임 키)`), `Cross Fail` (publisher acme, signed by B)
    failed with `…서명 키 ID C2516A06EDABEE88와 일치하는 신뢰 키가 없습니다
    (신뢰 키 2개)` (root + A; C revoked), and `Revoked Key` (signed by C)
    failed with `플러그인 서명 키 EBE37EA968D6B62E가 폐기되었습니다 — 다른
    키로 서명된 패키지를 사용하세요`, leaving no folders. Unit tests cover
    parse validation/limits, cache round-trip, publisher isolation, rotation
    within a publisher, tampered/outsider-signed delegations, revoked
    delegated keys and revoked root signers; static test vectors live in the
    tests module.
    Malformed key/revocation entries fail closed. Unsigned entries
    stay installable unless `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE=1|true|yes|on`
    (then `…에는 minisign 서명이 없습니다`), and
    `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNED_VERSION=1|true|yes|on` rejects
    signatures without a `version:` field (`플러그인 서명에 버전 정보(version:)가
    없습니다`); successful installs of signed packages end the notice with
    `· minisign 서명 검증됨` (or the publisher variant above). Once verified,
    the ZIP is unpacked
    **in memory** (`zip` crate; ≤ 64 entries, ≤ 8 MiB/file, ≤ 16 MiB total,
    forward-slash safe relative paths only, no `..`/absolute/drive/backslash,
    hidden metadata like `__MACOSX/` and `.DS_Store` skipped, directories
    skipped), and hands the `path → bytes` map to
    `AppCore::install_user_plugin(expected_id, &files)` on the UI thread.
    The core parses `plugin.json` with `plugin-host` (schema/kind/entry rules),
    rejects built-in ids and id mismatches between the index and
    `plugin.json`, requires the DSP `wasm` / visualizer `entry` file to be
    present, and writes via a staging folder + swap into
    `<config>/plugins/<id>/` (a failed validation leaves the old version
    intact); the local catalog refreshes immediately and the user enables the
    plugin with the normal local toggle. `제거` calls
    `AppCore::remove_user_plugin`, which deletes the folder and prunes
    `pluginsEnabled` / `activeVisualizer` / `actionPluginsEnabled` /
    `pluginParams`, rebuilding the DSP chain. Verified end-to-end with a local
    Node server: 5-card index with permissions, update of a pre-installed
    `pulse-lines` 0.9.0 → 1.0.0, bad hash / wrong id / HTTP 404 rejected with
    red section errors and no leftover folders, enabling the installed
    visualizer rendered its green bars in the player (Boa worker → GPUI
    canvas, `activeVisualizer: pulse-lines`), and `제거` removed the folder and
    reset `activeVisualizer` (header back to `0 / 4 사용 중`, cached offline
    index shown on the next start); unit tests cover index validation, ZIP
    path/traversal limits, hash/offline cache and core install/update/remove.
    Signatures were verified with a local Node fixture that generates a
    throwaway Ed25519 minisign key (legacy `Ed` algorithm, base64-wrapped
    `.pub`/`.sig`): a valid signature over the ZIP installed with `· minisign
    서명 검증됨`, a signature from a different key failed with
    `플러그인 서명 검증 실패: The signature was created with a different key…`,
    a trusted comment `version:9.9.9` on an index `1.2.3` failed with
    `서명된 플러그인 버전(9.9.9)이 인덱스 버전(1.2.3)과 다릅니다`, an unsigned
    entry installed normally by default, `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE=1`
    rejected the unsigned entry while signed entries (with or without
    `version:`) installed, and `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNED_VERSION=1`
    rejected the version-less signature while the matching one installed.
    Key rotation and revocation were verified with a two-key Node fixture
    (throwaway keys A and B, entries `signed-by-a`/`signed-by-b`):
    `MOMSORY_GPUI_PLUGIN_PUBKEY="<A>,<B>"` installed both packages (each
    notice ending `· minisign 서명 검증됨`), then with
    `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS=<16-hex key id of B>` the B-signed
    package was rejected (`플러그인 서명 키 2AEE42E395C7701D가 폐기되었습니다…`,
    red section error, no folder created) while the A-signed package still
    installed. Index-carried revocation was verified with a second two-key
    fixture whose `index.json` lists `revokedKeys: ["<key id of B>"]` and
    with no revocation env var: the cached index held the normalized id and
    the B-signed package failed with `플러그인 서명 키 96957AD28534EF6E가
    폐기되었습니다…` while the A-signed package installed. Unit tests cover
    multi-key selection, revocation by hex id / `.pub` / index `revokedKeys`
    (normalization, dedupe, limits, malformed entries), all-keys-revoked /
    no-key errors and environment parsing
  - **Native visualizer plugin host** (`src/visualizer.rs`): activating a
    `kind: "visualizer"` plugin in the Plugin Market replaces the skin's first
    `Spectrum` element (and the inline spectrum of the skinless player card,
    200×78) with a native GPUI canvas that replays the plugin's draw commands.
    The plugin source (`AppCore::get_visualizer_script`) is evaluated in
    **Boa**, a pure-Rust JavaScript engine (the `superui_boa_engine` 0.3.3 fork
    of Boa 0.21, the version line that resolves against GPUI's
    `icu_properties 2.4`), so there is no JS engine C toolchain, browser or
    WebView. The Boa context lives on a dedicated **`momsory-visualizer`
    worker thread** (`VisualizerWorker`, like the web build's Web Worker):
    script load/`onFrame` definition must finish within 1500 ms, the GPUI tick
    keeps at most one frame in flight and abandons the worker if a frame takes
    longer than 1200 ms, and a hung script therefore never blocks the UI
    thread. `onFrame(data)` receives
    `{ bars: number[32], width: 200, height: 78, dpr: 1, playing, time }` and
    its return value crosses the worker boundary only as
    `JSON.stringify(...)`. Sandbox limits: loop iterations 1,000,000 per call
    frame, recursion 64, stack 256 KiB, and a no-op `console` shim. The shim
    also provides Web Worker timers and `performance.now()` (ms since the
    worker started): `setTimeout(fn, delay, ...args)`, `setInterval`,
    `clearTimeout`/`clearInterval` and `queueMicrotask` (a 0 ms timer), with at
    most 64 active timers, intervals clamped to ≥ 4 ms and at most 32 timer
    callbacks per frame (the rest stay queued for the next frame; intervals
    reschedule from "now", so a long stall does not fire a burst). In the
    worker thread timers run in real time between frames (`recv_timeout` to
    the next due timestamp) and each frame also advances the clock to
    `data.time`; a throwing timer callback fails the plugin like a throwing
    `onFrame`. Verified in the GUI with a `timer-visualizer` fixture plugin
    (`setInterval` 140 ms cycling a tick counter, a 60 ms `setTimeout` boot
    flag, `performance.now()` text): three captures showed `tick 4 boot` /
    `now 1498`, `tick 2 boot` / `now 2093` and `tick 0 boot` / `now 2708`,
    with the yellow circle moving and the boot circle growing. Unit tests
    cover frame-clock timer ordering, cleared timers, extra callback args,
    the 4 ms interval clamp, the 32-callback/64-timer limits, timer exceptions
    and real-time firing in the worker thread.
    The shim also
    provides `self === globalThis`, `atob`/`btoa` (Latin-1, invalid input
    throws `InvalidCharacterError`), UTF-8 `TextEncoder`/`TextDecoder`
    (`fatal`, `ignoreBOM`, BOM stripping, U+FFFD for invalid bytes, only
    utf-8/utf8/unicode-1-1-utf-8 labels) and `structuredClone` (primitives,
    arrays, plain objects, Date, RegExp, Map, Set, ArrayBuffer and typed
    arrays; functions/unsupported prototypes throw `DataCloneError`).
    Verified in the GUI with a `webapi-visualizer` fixture plugin
    (`new TextEncoder().encode("한글😀")` decoded by `TextDecoder`,
    `structuredClone({label:"web"})`, `btoa("hi")`/`atob("aGk=")`): the skin
    Spectrum slot rendered `한글 😀 10` and `aGk= hi web true`; unit tests
    cover round-trips, UTF-8 bytes, BOM handling, cloning independence and the
    error paths. The shim also implements a bounded Web Worker **message
    channel**: `self.postMessage(message)` snapshots the value with
    `structuredClone` at post time into an outbox (at most 64 queued messages,
    extras dropped) which the host drains through
    `VisualizerHost::take_outgoing_messages` / `VisualizerWorker::poll_messages`
    (the GPUI tick discards them since the web contract paints only returned
    commands). Host→worker messages (`VisualizerHost::enqueue_message`,
    `VisualizerWorker::send_message`) enter a 64-message JSON inbox and are
    delivered FIFO to `self.onmessage` and then
    `addEventListener("message", fn)` listeners (deduplicated,
    `removeEventListener` supported, other event types ignored) as
    `{ type: "message", data, target, currentTarget, ... }` events, at most 32
    per frame/wake-up; a throwing handler fails the plugin with `message
    handler failed` and an uncopyable payload throws `DataCloneError`. In the
    worker thread a message wakes the timer wait immediately and its reply is
    forwarded to the host side. Verified in the GUI with `msg-visualizer`
    (`self.postMessage` every frame with `self.onmessage`/`addEventListener`
    registered: the Spectrum slot showed `post x51 listeners:0`,
    `onmessage:function`, `postMessage:function`) and `badmsg-visualizer`
    (`postMessage` of a function: notice `시각화 플러그인 실행 실패:
    badmsg-visualizer — 기본 스펙트럼으로 전환` with the built-in bars back).
    Unit tests cover inbox/outbox ordering, clone snapshots, listener
    add/remove/dedupe, inbox/outbox/callback limits, handler and clone errors,
    and the worker-thread exchange (frame, reply message, timer-posted
    message, handler error). The GPUI tick also acts as a host→worker
    **message producer**: whenever the play/pause status or the current track
    changes (including the initial state when a visualizer starts) it sends
    `{ type: "state", playing, track: { id, title, artist, album, durationMs }
    | null }` to the active visualizer's `onmessage` / `message` listeners —
    only on change, and as a GPUI extension (the web bootstrap owns
    `onmessage` for frames); `visualizer_host_state` builds the payload.
    Verified in the GUI with a `state-visualizer` fixture: clicking the `tone`
    track showed `state: tone / playing` + `frame playing:true`, and Space
    pause updated it to `state: tone / paused` + `frame playing:false`. The
    UI tick drains plugin→host `self.postMessage` output and consumes
    `{ "type": "notice", "text": "…" }` as the bottom notice via
    `parse_visualizer_notice` (trimmed, non-empty, at most 200 chars; the last
    valid notice in a tick wins, a worker failure notice still overrides it,
    other/invalid messages are ignored); unit test
    `outgoing_notice_messages_are_parsed_and_bounded` covers trimming, the
    200-char boundary and ignored shapes. `fetch(input, init)` returns a Promise for a
    Response-like object (`url`, `status`, `statusText`, `ok`, `bodyUsed`,
    `text()`, `json()`, `arrayBuffer()`, `bytes()`, `clone()`; a second body
    read rejects with TypeError and `clone()` rejects after consumption):
    `data:` URLs (base64 or percent-encoded UTF-8) resolve immediately, while
    `http(s)://` GETs are executed on background `momsory-viz-fetch` threads
    (2 MiB cap, up to 16 pending requests per plugin, redirects followed,
    status/reason/body for every HTTP status including 404 bodies, WinHTTP
    timeouts) and resolved between frames by the worker loop, so a slow
    network never blocks rendering or the 1200 ms frame budget. HTTP fetch is
    opt-in through `MOMSORY_GPUI_VISUALIZER_FETCH=1|true|yes|on` (otherwise
    the promise rejects with `network fetch is disabled`); only GET is
    supported and other schemes reject with TypeError. Promise jobs run after
    every timer/message/frame evaluation, so `.then` chains update state
    before the next `onFrame`. Verified in the GUI with a `fetch-visualizer`
    fixture (data URL JSON `{"label":"데이터","n":7}` → `데이터:7`, local HTTP
    200 `안녕 fetch` → `200:true:안녕 fetch`, HTTP 404 → `404:false:nope`);
    unit tests cover data-URL text/json/arrayBuffer/bytes/clone/bodyUsed and
    rejections, background HTTP 200/404/size-cap/connection errors, the
    network gate, the 16 pending limit, worker-thread fetching and the env
    flag. Commands
    are parsed with the web host's defaults/limits (512 commands, 64-point
    polylines, 200-char text) for `rect`, `vgradient` (16 horizontal bands),
    `circle`, `ring`, `line`, `polyline` and `text` (shaped GPUI line, CSS
    `font` size/weight/family), painted scaled from 200×78 into the host rect.
    Toggling the plugin off, a script error, a runtime throw, an init/frame
    timeout or a dead worker falls back to the built-in spectrum bars (a failed
    plugin is remembered until another plugin is selected, with a
    notice/toast). `#hex`, `rgb()/rgba()` and the common named CSS colors are
    accepted
  - **Analog VU meter** (`src/vu_analog.rs`): activating the built-in
    `kind: "vumeter"` plugin (`vumeter`) loads the AIMP VU skin bundle from
    `AppCore::get_vumeter_skins` (built-in `meter1`/`meter2` ZIPs plus `.zip`/
    folder skins from `<config>/plugins/vumeter` and `plugins/vumeter`)
    instead of starting a Boa worker. The bundle's `data:image/png` layers
    (background, face, needle, glass) are decoded for GPUI; the stage replaces
    the skin's `Spectrum` slot (or `VuMeter` slots when the skin has no
    `Spectrum`, same rule as the web `SkinRenderer`) and the skinless player
    card's visualizer area. Dual-panel skins fit a 1280:405 stage, single-panel
    skins use their own aspect with the active skin id caption; the background
    is width-filled and vertically centered like the web CSS. Needles follow
    the web `VuMeterAnalog` ballistics: RMS level → dB (`level*48-48`),
    piecewise AIMP `[VU_L]`/`[VU_R]`/`[VU]` angle mapping, attack/release
    mobility (defaults 0.08/0.03, factor 0.01..0.6 per 60 fps frame) and a
    smooth fall to the minimum angle when not playing. The needle pixmap is
    pre-rotated around `PivotPointX/Y` (bilinear, clockwise) into a GPUI
    `RenderImage` only when its 0.5° angle bucket changes and at most every
    50 ms; the rotated image is capped at 512 px on its long side.
    Right-click the meter for the flattened skin picker (`VU 미터 스킨`,
    refreshed on open, check mark, `내장` badge, footer hint); selecting a
    skin calls `AppCore::set_vumeter_skin` (persisted as `vumeterSkin`) and
    snaps the needles to the new skin's minimum angle. A failed skin load
    shows `VU 미터를 불러오지 못했습니다: <id> — 기본 스펙트럼으로 전환` and
    keeps the built-in spectrum bars. Verified in the GUI with a generated
    5 s 440 Hz WAV and settings `activeVisualizer: "vumeter"`,
    `vumeterSkin: "meter1"`: the Modern skin's Spectrum slot rendered
    `meter1` (background, two faces, moving needles, glass); at rest both
    needles sat at -45° and while playing they swung to the ~0 dB mark
    (vertical). Right-click opened the picker listing `000-test` (a fixture
    AIMP zip), the user's zips and `meter1`/`meter2` with `내장` badges and a
    check on the active skin; selecting `000-test` switched to its teal
    meter2 layers and showed `VU 미터 스킨: 000-test (000-test)` (persisted
    `vumeterSkin: "000-test"`), selecting `AEG` rendered the single-panel
    square meter with its `aeg` caption and notice `VU 미터 스킨: AEG (aeg)`
    (persisted `aeg`). A fresh profile with empty settings activated the
    plugin from Plugin Market (`플러그인 vumeter: 사용`, `1 / 4 사용 중`) and
    showed the analog meter on the Player tab; picking `Hitachi 7500` from
    the menu rendered that user-added zip (`VU 미터 스킨: Hitachi 7500
    (hitachi 7500)`). Unit tests cover the angle curve (including reversed
    AEG angles), smoothing defaults/clamps, clockwise needle rotation + 512 px
    cap, stub-bundle loading/needle animation/stopped fallback and
    corrupt-layer errors
  - **Plugin pages (`tool` plugins + `looks` / `storage` capabilities)**
    (Glint-style `places` / `may`, `src/plugin_page.rs`): a plugin manifest may
    now use `"kind": "tool"` with a safe relative JS `entry` (default
    `visualizer.js`), `places: [{ id, label, icon? }]` (1–8 sidebar pages;
    kebab ids, unique, labels 1–40 chars, optional kebab icon name) and
    `may: [{ capability, why }]` (up to 6; supported capabilities are `looks`
    and `storage`, each with a 1–200 char reason). Only `tool` may declare
    `places`/`may`, `params` are still DSP-only, unknown capabilities/duplicates
    are rejected, and a tool without places or with an unsafe entry fails
    manifest validation. Tool plugins are enabled/disabled through the
    existing action-tool list (`actionPluginsEnabled`, pruned on load for
    `action` **and** `tool`), appear in the Plugin Market with a `TOOL` badge,
    `페이지 N개` and a `요청 권한: capability — why` line per capability, and
    the remote index accepts the `tool` kind (with a `TOOL` filter chip).
    `AppCore::plugin_script` returns the installed tool's JS source. Enabled
    tool places appear as sidebar nav rows (icon mapped from `icon` with a
    puzzle fallback); clicking one starts a Boa worker thread
    (`momsory-plugin-page`, spawned without waiting for script evaluation, so a
    slow script never blocks opening the page) with the visualizer runtime
    limits, a no-op `console`, `self = globalThis`, required
    `onmessage(event)` and `postMessage(message)` (JSON clone via
    stringify/parse), and sends `{type:"init", theme, themeId, storage, plugin,
    place, skin, userThemes, bundleThemes}` where `theme` is the kept theme (or the current
    Mix Try on) as portable theme JSON — a live preview from a previously open
    plugin page is discarded, not handed to the new page — `themeId` is that
    active theme's id (so pages can restore a manual save id; `""` when no
    theme is loaded), `storage` is the plugin's stored JSON object (`{}` unless the plugin
    was granted `storage`), `skin` is a read-only plain-data snapshot of the
    active player skin (`{id, name, colors: {"<token>": "#rrggbb"},
    chromePalette: {panel, panelAlt, text, muted, border, control, onControl,
    accent, accentAlt} | null}`, or `null` when no skin is loaded) for the
    one-way theme ← skin bridge — colors only, never elements/resources/fonts,
    and tool pages still have no skin APIs and can never write `skin.json` —
    and `userThemes` lists non-built-in theme ids currently on disk
    (`<themes>/*.json`, built-ins excluded) so pages can warn before
    overwriting an existing theme; `bundleThemes` is the subset owned by a
    `<themes>/<id>/theme.json` bundle folder (`palette::is_bundle_theme_dir`),
    which must not become `<id>.json` save targets (Theme Studio rejects them
    inline before the host's own `theme-save` guard would fire).
    Host→plugin events are `{type:"event", id, action, value?}`
    (`action` = `click`, `toggle`, `change` for committed choices/sliders/
    inputs, `input` for every live edit of an inline input before commit, or
    `cancel` with the control id when the inline editor is dismissed without
    committing; plugins that ignore `cancel` keep the live state; a
    `clipboard-read` request is answered with `action` = `clipboard` and
    `value` = the clipboard text, or `""` when unavailable/over 64 KiB);
    plugin→host messages (max 16 per call) are `{type:"ui", tree}` (declarative
    page tree rendered natively with GPUI — no DOM/Canvas), `theme-preview` /
    `theme-save` (gated by the `looks` capability), `storage-set` (gated by the
    `storage` capability), `copy` (`{type:"copy", text}`: non-empty UTF-8 text
    up to 64 KiB is written to the system clipboard with
    `cx.write_to_clipboard(ClipboardItem::new_string(..))`; needs no capability,
    the host posts no notice itself, and a missing/empty/oversized `text`
    shows the page error `copy 메시지에 text 문자열이 필요합니다` /
    `복사할 텍스트가 비어 있습니다` / `복사할 텍스트가 너무 큽니다 (최대 64
    KiB)`), `clipboard-read` (`{type:"clipboard-read", id}`: control id
    `[A-Za-z0-9_-]{1,64}`, needs no capability; the host reads the system
    clipboard synchronously with `cx.read_from_clipboard().and_then(|i|
    i.text())`, drops empty or over-64-KiB text to `""`, and pushes
    `{type:"event", id, action:"clipboard", value}` onto the request queue;
    invalid ids show `clipboard-read: id는 영문/숫자/-/_ 1~64자여야 합니다`),
    `tick` (`{type:"tick", intervalMs}`: `0` turns ticking off, an
    integer `100–5000` opts in or reschedules; needs no capability) and
    `notice`. Requests are **asynchronous**
    (`PageWorker::send` + `try_recv`, polled by the UI tick): the page shows
    `처리 중… (N)` in the header (queued + in-flight **user** request count;
    ticks are excluded) and `플러그인의 화면을 기다리는 중…` until the first UI,
    keeps at most one
    request in flight, queues up to 16 events FIFO (queued live `input` events
    for the same control coalesce to the latest text; the oldest event is
    dropped when full), and a 1200 ms timeout or a throwing script shows an
    error banner instead of crashing or freezing the window; closing/leaving
    the page drops the worker and discards late replies (`PageWorker::request`
    remains as a blocking helper for tests/embedders). Host-driven ticks for
    animated pages: when the active page opts in, the 33 ms UI tick runs
    `queue_plugin_page_tick`, which enqueues `{type:"tick", now, elapsedMs,
    deltaMs}` (Unix ms, ms since the page opened, ms since the previous tick
    or since ticking was armed) once due. `parse_tick_interval` accepts only
    `0` (off) or an integer 100–5000 (otherwise the page error `tick 간격은
    0(끄기) 또는 100–5000(ms) 정수여야 합니다` is shown), and each valid tick
    message rearms the schedule (`last_tick_at`, `next_tick_at`). At most one
    tick waits in the queue, no tick is queued while a tick request is in
    flight (a slow worker never accumulates ticks), ticks never displace or
    drop queued user events (a tick is skipped while the 16-slot queue is
    full), and failed workers receive no ticks. `PluginPageInflight { sent_at,
    tick }` marks tick requests so `pending_plugin_page_requests` leaves them
    out of `처리 중… (N)`. Closing/leaving the page drops the tick schedule with
    the runtime and worker.
    Declarative nodes: `heading`, `text` (`muted`), `row`, `column`, `button`
    (`primary`), `choice` (`value` + 1–32 string/`{value,label}` options, ◀/▶
    wrapping through `choice_neighbor`), `toggle`, `input` (`value`, optional
    `placeholder` 1–80 chars, `color` flag − `true` renders a ColorSelect
    picker, `maxLength` 1–200),
    `slider` (finite numeric `value` in `min..max`, `step > 0`, optional `unit`
    1–12 chars; ◀/▶ step through `step_page_number` with float-noise rounding,
    buttons disabled at the bounds, display via `format_page_number`),
    `divider` (1 px horizontal rule in `border_soft`), `section` (a titled
    collapsible group: required `title` 1–80 chars, optional `id`
    `[A-Za-z0-9_-]{1,64}`, optional `collapsed` hint defaulting to `false`,
    and a `children` array of up to 24 nodes) and `tabs` (horizontal tab strip:
    optional `id`, `tabs` array of 1–8 `{id, label, children}` entries with
    unique kebab/page ids, 1–80 char labels and up to 24 children each). A section renders as a rounded
    bordered card: the header row is clickable (chevron `▾`/`▸`, bold title,
    `접기`/`펼치기` hint, hover background) and the expanded body is indented
    under a top border; collapsed sections do not build their children's
    elements at all. **Collapse state is host-local and never sent to the
    plugin**: `SectionCollapseState` keeps an override map keyed by
    `<plugin-id>::id:<id>` or `<plugin-id>::title:<title>` (an explicit `id`
    keeps the user's choice when the title changes; plugins never share keys),
    `is_collapsed` lets a user override win over the plugin's `collapsed` hint,
    and `toggle` flips and records it before `cx.notify()`. Overrides are
    persisted under `pluginPageSections` in `<config>/gpui-state.json`
    (camelCase next to `activeTheme` / `libraryGridTracks`): every toggle
    writes via `persist_theme_state`, and startup restores them through
    `SectionCollapseState::from_overrides` (empty keys and keys over 160 chars
    are dropped, at most `MAX_SECTION_OVERRIDES = 512` entries kept, older
    state files without the field start empty), so sections stay open or
    closed across plugin re-renders, page re-entry and app restarts. The
    plugin receives no event for toggles. GUI-verified without captures
    (2-track fixture, `Theme Studio`): expanding `스타일` from the default
    collapsed hint wrote `"pluginPageSections":{"theme-studio::id:style":
    false}`; after restarting the app and reopening Theme Studio, one click on
    the same header collapsed it again and updated the entry to `true`,
    proving the saved `false` override had been restored. Unit tests cover the
    `from_overrides`/`overrides` round-trip, invalid/overlong key filtering,
    the 512-entry cap, and `PrototypeState` camelCase serialization with old
    files defaulting to `{}`. `toggle` enforces the same 512 cap at runtime:
    once 512 distinct sections are recorded a new section stays at its
    `collapsed` hint (no map growth past what a reload would keep) while
    existing overrides still flip. Deleting a user plugin (`remove_user_plugin`)
    calls `SectionCollapseState::remove_plugin(id)` and persists the pruned map
    when entries were dropped, so removed plugins do not leave stale section
    keys in `gpui-state.json` (the `<id>::` prefix keeps similar ids apart:
    removing `other` leaves `other-plugin::id:style`). `input`
    controls show a clickable value row (plus a swatch parsed from the color
    value when `color: true`); clicking opens one shared inline editor
    (`plugin_page_input`, focused automatically) with `적용`/`취소`, where
    Enter or `적용` sends the trimmed string truncated to `maxLength` as a
    `change` event; `취소` closes the editor and sends a `cancel` event with the
    control id (a plugin may revert the live state it applied for `input`
    previews; plugins that do not handle `cancel` simply ignore it). While the
    editor is open every text
    change sends a live `input` event with the same trimmed/truncated value
    (`plugin_page_syncing_input` suppresses the seeding change when the editor
    opens), so plugins can validate or live-preview partial values before
    commit; sliders send numeric `change` events. When a new `ui` tree no
    longer contains the edited control (e.g. a toggle hid the input),
    `page_tree_has_control` detects it and the host drops the inline editor
    instead of letting it reappear later with a stale value (unit test
    `page_tree_control_lookup_finds_nested_controls_only` covers nested
    row/section lookup, every control kind, and that headings/sections/option
    values/dividers are not control ids).
    Limits are 200 nodes, depth 8, 24 children per row/column/section/tab, 8
    tabs, 32 options, 120/400/80/80/200/80/12 char text bounds and
    `[A-Za-z0-9_-]{1,64}` control ids, with unknown types/oversized or
    out-of-range nodes rejected by `parse_page_tree`. Each non-trivial node
    kind renders in its own `#[inline(never)]` helper (`plugin_page_row`,
    `plugin_page_section`, `plugin_page_tabs`, `plugin_page_choice`, …) because
    the debug build's single match frame was ~443 KiB and nested sections/rows
    overflowed the main thread stack at depth 2; `plugin_page_node` is now only
    a small dispatcher.
    **Tabs (`tabs` node)** (2026-12-30): the host renders a horizontal tab
    strip (`plugin_page_tabs`): the active tab uses the accent background and
    only its children are built; clicking a tab records the choice in
    `plugin_page_tabs` (persisted as `pluginPageTabs` in `gpui-state.json`,
    keyed `<plugin-id>::id:<id>` or `<plugin-id>::tabs`; missing/unknown ids
    fall back to the first tab, removed plugins drop their keys) and never sends
    an event to the plugin. `page_tree_has_control` and inline-editor cleanup
    cross children of inactive tabs. **Color picker for `input` with
    `color: true`** (2026-12-30): `plugin_page_color_input` renders a
    gpui-component `ColorSelect` bound to a per-control `ColorPickerState`
    (created lazily per `<plugin-id>::<input id>`, cleared when the page
    closes) instead of the inline text editor; the popover has Palette/HSLA
    tabs, featured + palette swatches, HSLA sliders and a hex field. Committed
    picks (palette click / hex Enter, which close the popover) send `change`
    with `#rrggbb`; slider drags while the popover is open send coalesced
    `input` events (live preview without polluting undo history; Theme Studio's
    undo commits a pending `liveBase` first). The picker re-syncs from the node
    value (`set_value`/`clear_value`, no event) when presets, undo/redo or JSON
    paste change it. Theme Studio now uses this protocol with **horizontal tabs**
    `프리셋 / 기본 정보 / 스타일 / 색상 / 미리보기 · 저장` (`tabs` id `studio`)
    replacing its five vertical sections (section nodes stay supported for
    other pages), a **margin slider** `재생 바·재생목록 여백 (margin · 0 = 그리드)`
    (0–32 px, step 1, unit px, default 14) in the 스타일 tab, and **ColorSelect
    pickers** for the 14 color fields in the 색상 tab. The plugin page frame
    matches Theme Gallery and Plugin Market (2026-12-30): flat on `panel_alt`
    with the same `p.space(18)` page padding and `gap(12)`, a 22 px bold page
    title (`page.place_label`, i.e. `Theme Studio`) with a 12 px muted subtitle
    (`plugin_name · plugin_id · 플러그인 페이지`), optional permission chips,
    and one scroll area directly below; the earlier rounded inner card
    (`PLUGIN PAGE` header + 16 px inner padding) was removed, and Theme Studio
    no longer emits its own `heading` node (the frame supplies the title).
    **Live preview reaches the Player view** (2026-12-30): leaving a plugin
    page for Player keeps the live `plugin_theme_preview` applied while
    dropping the page worker (`close_plugin_page_keeping_preview`), so Theme
    Studio edits show on the playing bar and playlist before saving (reopening
    Theme Studio restores the preview from the stored draft). Leaving for
    Theme Gallery, Plugin Market or Skin Maker clears the preview and restores
    the kept/mixed palette (`view_keeps_plugin_theme_preview`), as do opening
    another plugin page, `theme-save`, Try on/Take it off, Mix Try on and theme
    reloads. GUI-verified (2-track fixture, 1196×768): the Theme Studio page
    rendered flat with its 22 px title at the same left/top padding as the
    other pages; stepping margin 14 → 0 in the 스타일 tab wrote draft
    `margin: 0` and, after clicking Player **without saving**
    (`themes/midnight-studio-custom.json` absent), the playing bar and playlist
    showed the flush square grid preview. Earlier frames also verified tabs
    with 프리셋 active, the 색상 tab's 14 framed ColorSelect fields, clicking
    `배경 (bg)` opening the Palette/HSLA popover, and selecting a green swatch
    changing bg to `#16a34a` in the draft; the sidebar brand showed `momsory` +
    `v0.1.7` and the title bar `momsory v0.1.7 · GPUI native prototype`. Unit
    tests `page_tabs_parse_and_control_lookup_crosses_tabs`,
    `theme_studio_tabs_and_margin_style_preview_save`,
    `theme_style_margin_parse_grid_export_and_mix`,
    `hsla_to_hex_roundtrips_theme_colors_opaquely`,
    `plugin_theme_preview_stays_only_on_player_and_plugin_page` and the updated
    `prototype_state_grid_mode_defaults_off_and_round_trips` cover the node,
    Theme Studio tabs/margin/copy/save/reopen, margin grid semantics,
    `pluginPageTabs` persistence and the preview-retention policy. With `looks`,
    the host validates `theme-preview`
    themes with `palette::validate_theme_file` for a kebab id, resolves fonts,
    applies the palette live as `plugin_theme_preview` (taking precedence in
    `palette()` and applied to gpui-kit; kept when leaving for Player, cleared
    by the actions listed above), and `theme-save` writes canonical
    `theme_to_json` to `<themes>/<id>.json`, reloads/keeps it as active and
    persists `activeTheme` (notice `플러그인 테마 저장: name (id) → path`);
    the saved id's remote-gallery install record is forgotten via
    `remote_themes::forget_installed`, so the gallery no longer treats the
    plugin-saved file as the installed remote package. `theme-save` refuses
    built-in ids and ids owned by a local bundle folder
    (`palette::is_bundle_theme_dir`: `<themes>/<id>/theme.json`) with
    `번들 테마 폴더가 있는 id에는 저장할 수 없습니다: <id> (다른 이름을
    사용하세요)` instead of writing an `<id>.json` that would shadow the folder.
    A host-side rejection (theme-save/theme-preview/storage errors) keeps the
    plugin's tree rendered under the error banner (banner above the nodes,
    full-width bordered row) so the user can correct the input and retry; the
    banner alone fills the body when no tree has been posted yet, and a dead
    worker (script error reply or `플러그인 페이지 응답 시간 초과`) drops the
    tree and any open inline editor so dead controls are not shown under the
    banner. GUI
    verified: saving Theme Studio with `saveId` `hand-bundle` against a
    `themes/hand-bundle/theme.json` fixture showed the error banner + bottom
    notice, wrote no `hand-bundle.json` and left the bundle folder intact, then
    changing `saveId` to `gui-ok` and saving wrote `themes/gui-ok.json` and
    persisted `activeTheme: gui-ok`.
    With `storage`, `storage-set` must carry a JSON object (validated by
    `validate_plugin_storage`: at most 64 KiB pretty-serialized and nesting
    depth 16) and is written to `<config>/plugin-storage/<plugin-id>.json`;
    loading a corrupt or non-object file falls back to `{}` via
    `parse_plugin_storage`, the plugin's id is kebab-validated so the path
    cannot escape the folder, and storage messages without the capability are
    rejected with a permission error. Uninstalling a user plugin
    (`remove_user_plugin`) deletes its `<config>/plugin-storage/<id>.json` via
    `remove_plugin_storage` (invalid ids and missing files are
    no-ops, so the path cannot escape the storage folder), so stale settings do
    not leak into a later reinstall; unit test
    `removing_plugin_storage_deletes_only_that_plugins_file` covers deleting
    one id while leaving other files, repeat/missing ids, invalid/traversal
    ids and a missing storage directory.
    Leaving the page or disabling the plugin drops the worker; entering Theme
    Gallery, Plugin Market or Skin Maker also clears the preview back to the
    kept/mixed theme. Since 2026-12-30 a live preview from a plugin page is
    kept when walking to the Player view (Theme Studio edits show on the
    playing bar/playlist before saving; reopening the page re-previews the
    stored draft). GUI verified
    with fixture `theme-studio-demo` (enabled in settings): sidebar showed
    `Theme Studio`, the page header showed `PLUGIN PAGE · Theme Studio ·
    Theme Studio (fixture) · theme-studio-demo` and the `looks · 테마
    미리보기와 저장` chip; toggling `자동 미리보기` → `켜짐` and the accent
    choice Violet → Amber applied the amber theme live across the whole window
    (`미리보기 요청 1회`); `저장 후 유지` wrote `themes/studio-amber.json`
    (canonical `momsory: theme`, accent `#ffb347`, bg `#1b1305`, Segoe UI /
    Consolas) with the save notice and kept the amber theme after leaving the
    page; the Plugin Market card showed `TOOL`, `요청 권한: looks — 테마
    미리보기와 저장`, `페이지 1개`, `사용 중` (`1 / 5 사용 중`); a later Try on
    of Violet previewed purple and clicking Player restored the saved amber
    theme (the earlier fixture left its preview only after a save; since
    2026-12-30 an unsaved live preview survives into Player). A second fixture pass with
    `input` + `slider` nodes (also camelCase control id `accentHex`): the page
    showed the `강조 색 HEX (#rrggbb)` row with a `#b388ff` swatch/value and the
    `패널 불투명도 (%)` slider at `90 %`; clicking the input opened the inline
    editor pre-filled with `#b388ff` + `적용`/`취소`, replacing it with
    `#ff3366` and pressing Enter sent `change` and re-rendered the swatch/value
    as `#ff3366` (`hex=#ff3366` in the status text); two ▶ clicks stepped the
    slider `90 % → 95 % → 100 %`, disabled ▶ at the max and updated
    `opacity=100`; `Try on` previewed the pink `#ff3366` accent live across the
    window with notice `Try on: Studio violet 100 · #ff3366` and
    `미리보기 요청 1회`. A third fixture pass added the `storage` capability
    (header chips `looks · 테마 미리보기와 저장` and `storage · 테마 스튜디오
    설정을 기억`): changing hex to `#ff3366`, stepping the slider to `100 %`
    and toggling 자동 미리보기 wrote
    `plugin-storage/theme-studio-demo.json` = `{accent:"violet",
    hex:"#ff3366", opacity:100, auto:true}`; leaving to Player and reopening
    Theme Studio restored `#ff3366`, `100 %`, `켜짐` and the status
    `hex=#ff3366 · opacity=100 · auto=true` (fresh worker, `미리보기 요청
    0회`). A fourth fixture pass exercised live input: clicking the hex field
    opened the editor, pasting `#00d0ff` (without Enter) sent only an `input`
    event and immediately previewed the cyan accent across the window with
    notice `입력 미리보기: #00d0ff` and `미리보기 요청 1회`, while the storage
    file still did not exist; pressing Enter then sent `change`, closed the
    editor, persisted `plugin-storage/theme-studio-demo.json` =
    `{accent:"violet", hex:"#00d0ff", opacity:90, auto:false}`, showed the
    cyan swatch/`#00d0ff` row, notice `적용됨: #00d0ff` and `미리보기 요청
    2회`. A fifth fixture pass (slow worker) proved the asynchronous path: a
    script busy-computing 900k iterations before defining `onmessage` let the
    page open immediately with `처리 중… (1)` in the header and
    `플러그인의 화면을 기다리는 중…` in the body, then rendered once the reply
    arrived; a slow `Try on` (900k iterations) showed `처리 중… (1)` while the
    previous UI stayed visible and then applied its violet theme preview +
    `느린 Try on 완료: violet`; clicking `Try on` and immediately navigating to
    Player switched views right away, restored the saved theme and discarded
    the late reply (no delayed preview or notice). A sixth fixture pass drove
    host ticks with a user `tool` plugin `tick-demo`
    (`<config>/plugins/tick-demo`, enabled alone via `actionPluginsEnabled`):
    the sidebar gained `Tick Demo` and the page showed header `PLUGIN PAGE ·
    Tick Demo · Tick Demo · tick-demo`, body `틱 수: 0 · 경과: 0ms · 마지막
    delta: 0ms (정지됨)`, slider `500 ms` and buttons `틱 시작` / `틱 정지`
    (still `틱 수: 0` after 1.3 s stopped); `틱 시작` produced `틱 수: 4 · 경과:
    13519ms · 마지막 delta: 518ms (동작 중)` and 1.1 s later `틱 수: 7 · 경과:
    15071ms · 마지막 delta: 517ms`, with no `처리 중…` header while ticks ran;
    clicking the slider ▶ three times while running showed `800 ms` and ticks
    at ~800 ms (`틱 수: 29 ... delta: 840ms`, 1.5 s later `틱 수: 31 ... delta:
    834ms`); `틱 정지` froze the page at `틱 수: 41 · 경과: 38808ms · 마지막
    delta: 828ms (정지됨)` (still 41 after 1.5 s); starting again, leaving to
    Player and reopening Tick Demo showed a fresh worker with `틱 수: 0 · 경과:
    0ms · 마지막 delta: 0ms (정지됨)` and `500 ms`, so the old page's tick
    schedule was dropped. Unit tests cover page tree
    parsing/limits (including input/slider validation), choice wrapping,
    slider stepping/formatting, storage object/size/depth validation and
    corrupt-file fallback, worker init/event and async `send`/`try_recv`
    round-trips, failed scripts (reported on the first request, not at
    spawn), `parse_tick_interval` bounds/errors, worker tick opt-in + tick
    replies, and `pending_plugin_page_requests` excluding ticks. Limits:
    requests run asynchronously on the worker thread and never
    block the UI (a timed-out 1200 ms request or a runaway script shows an
    error banner); page scripts have no JS timers/fetch/file APIs (only the
    `storage`-gated JSON store, `looks`-gated theme messages and opt-in host
    `tick` messages for animation/clock updates); input
    controls edit one field at a time (no blur commit; each live keystroke
    queues an `input` request, coalesced while one is in flight), and one
    `looks` capability covers both preview and save
  - **Built-in Theme Studio plugin** (`plugins/theme-studio/plugin.json` +
    `main.js`, embedded in `app-core` via `BUILTIN_THEME_STUDIO_MANIFEST` /
    `BUILTIN_THEME_STUDIO_JS` as built-in `tool` plugin **Theme Studio**
    1.0.0, disabled by default; enable it with Plugin Market `사용` or
    `actionPluginsEnabled: ["theme-studio"]`): declares one place
    (`studio`, `Theme Studio`, `palette`) and capabilities `looks` +
    `storage`. Its page edits the whole app theme with the declarative
    controls: `프리셋` — a `색상 프리셋` choice over Nord, Dracula, Catppuccin
    Mocha, Gruvbox Dark, Tokyo Night, Solarized Dark, One Dark, Rosé Pine and
    light Catppuccin Latte (selecting one immediately replaces all 14 colors
    and `mode` while keeping name/author/about/fonts/style, deriving the
    secondary tokens with `mixHex` like `palette.rs` and showing `프리셋 적용:
    <name>`). Both preset choices are **derived from the current state on
    every render** — `currentPresetId()` compares `mode` and all 14 colors with
    each preset's `mode` / `presetColors()` (switching only the mode, e.g.
    Dracula colors in light mode, shows `사용자 지정` until a preset is applied
    again) and `currentFontPresetId()` compares the UI/mono pair with
    `FONT_PRESETS` case-insensitively (`sameFontStack` lowercases both sides,
    since font families resolve case-insensitively on Windows; the entered
    spelling stays in the theme — e.g. `segoe ui` + `CASCADIA MONO` shows the
    `segoe` preset, covered in
    `theme_studio_preset_choices_follow_current_colors_and_fonts`) — so reopening Theme Studio on a saved draft or
    kept theme shows the preset that actually matches (previously the choices
    fell back to index 0, showing `Nord` / `기본 글꼴 (비움)` for any custom
    colors or saved draft) and undo/redo, reload and raw color/font edits
    update them too. When nothing matches, the choice value is the sentinel
    `사용자 지정`, which is deliberately not one of the 9 options: the host
    renders it verbatim and ◀/▶ jump straight to the first/last preset through
    `choice_neighbor`'s unknown-value fallback (a direct `change` with the
    sentinel is ignored). The next choice is a `글꼴 프리셋` choice over `기본 글꼴 (비움)`, `Segoe UI +
    Cascadia Mono`, `Inter + JetBrains Mono`, `Georgia + Consolas`,
    `Bahnschrift + Cascadia Code`, `Malgun Gothic + Consolas`, `Trebuchet MS +
    Lucida Console`, `Verdana + Consolas` and `Arial + Courier New` (selecting
    one sets the UI/mono names immediately with notice `글꼴 프리셋 적용:
    <name>`; the first clears both so `fonts` is omitted from preview/save and
    missing installed families fall through the normal font resolution).
    Unit test `theme_studio_font_stacks_preview_validate_save_and_reopen`
    covers array font stacks from `init.theme` (3-family UI, 4-family mono),
    duplicate/space normalization on commit, array export in preview and
    `theme-save`, single-family strings matching the `Georgia + Consolas`
    preset, invalid 5-family and bad-character stacks blocking preview with
    the inline error, reopening a fresh page with the array-font preview
    theme, and the `기본 글꼴 (비움)` preset clearing both stacks; a GUI launch
    smoke (no captures) opened Theme Studio on the built binary with the
    process alive and no stderr errors. Unit test
    `theme_studio_font_stacks_accept_korean_family_names` covers Korean /
    Unicode family names (`맑은 고딕, Segoe UI`, `나눔고딕, Consolas` from
    `init.theme`, editing to `맑은 고딕, Segoe UI, 바탕`, `Consolas, Ébrima`)
    previewing as arrays with no inline error, while an emoji (`Consolas 😀`)
    is still rejected with the 고정폭 stack error and no preview.
    Unit tests `plugin_copy_message_validates_text_bounds` (missing/non-string
    or empty `text`, exact 64 KiB accepted, 64 KiB + 1 byte and multi-byte
    UTF-8 overflow rejected) and
    `theme_studio_copy_json_copies_current_draft_without_changing_history`
    (pretty JSON of the edited draft keeping only non-default style keys:
    widget scales kept while `corners`/`stripes`/`density`/`backdrop`/`motion`/
    `textScale`/`typeRoles` defaults are omitted; non-default corners round,
    stripes true, density compact, backdrop gradient, motion reduced,
    textScale 1.1 and `typeRoles {"heading":1.2}` are kept; styled copy is
    accepted by a fresh worker's paste path; notice, no preview/save/storage
    side effects, dirty line kept, undo still reverts the edit, invalid color
    blocks with `JSON 복사 불가: …`) cover the clipboard action. GUI-verified
    without captures (before default-style stripping): clicking `JSON 복사` in
    Theme Studio on the built-in `Midnight Studio` put 2-space-indented JSON on
    the Windows clipboard (`name: "Midnight Studio"`, `accent: "#ffa42b"`,
    `mode: "dark"`), read back with `Get-Clipboard -Raw`.
    For pasting, unit tests `plugin_clipboard_read_request_validates_control_id`
    (valid ids, missing/empty/bad/65-char/non-string) and
    `theme_studio_paste_json_from_clipboard_imports_theme` (click sends only
    `clipboard-read`; a `clipboard` reply with a full theme loads
    name/author/about/tags/mode/14 colors/UI font stack/mono font/
    style.widgetScales, persists the draft, notifies `JSON 붙여넣기: <name>`,
    marks dirty, and undoes in one step; empty clipboard, malformed JSON,
    non-theme JSON, missing accent, missing/version-2 `version` and unknown
    fields (top level, colors, fonts, style, typeRoles, widgetScales) are
    rejected with notices and no preview/storage/undo entry) cover
    `JSON 붙여넣기`. GUI-verified without
    captures: after `Set-Clipboard` to a `Clipboard Import` theme JSON
    (`accent: #58a6ff`, `fonts.ui: ["Inter", "Segoe UI"]`, `style.corners:
    "soft"`, `textScale: 1.05`, `widgetScales: {sidebar: 1.1, pages: 0.95}`,
    tags `paste/clip`), clicking `JSON 붙여넣기` in Theme Studio wrote draft
    `name: "Clipboard Import"`, `accent: #58a6ff`, `mode: "dark"`, `uiFont:
    "Inter, Segoe UI"`, `corners: "soft"`, `textScale: 1.05`,
    `widgetSidebar: 1.1`, `widgetPages: 0.95`, `tags: ["paste", "clip"]` to
    `plugin-storage/theme-studio.json` with the process alive and no stderr
    errors. Unit test `theme_studio_minimal_theme_derives_secondary_colors`
    covers a pasted 4-color theme deriving `panelAlt #25313c`, `border
    #39444f`, `borderSoft #293540`, `muted #a0a8b1`, `dim #757e88`,
    `accentAlt #e89c42`, `control #25313c`, `onControl #eef4fa`, `coverBg
    #131d27`, `glow #ffaa44`, plus an init theme with explicit `muted
    #123456` / `accentAlt #ABCDEF` keeping those (lowercased) while deriving
    the rest. GUI-verified without captures: pasting the minimal `Minimal GUI`
    JSON from the clipboard wrote exactly those derived colors to the draft in
    `plugin-storage/theme-studio.json` with the process alive and no stderr
    errors.
    Unit test `theme_studio_existing_theme_ids_mark_overwrite` covers
    `init.userThemes` filtering (`overwrite-test` / `midnight-studio-custom`
    kept; uppercase, too short, non-string and null entries ignored), the
    ` (기존 테마 덮어쓰기)` preview suffix and `덮어쓰기 저장` label, renaming to
    a fresh id clearing both, the built-in name still mapping to
    `midnight-studio-custom` (warning that custom id), saving a new id marking
    it as existing for the next save, and no warning without `userThemes`.
    Unit test `theme_studio_non_ascii_name_uses_deterministic_save_id` covers
    a Korean name (`봄날 테마`) deriving a `studio-theme-<base36>` id that stays
    identical across tree renders, `theme-save`, a second save, and a fresh
    session; after saving, the preview gains ` (기존 테마 덮어쓰기)` and the
    button becomes `덮어쓰기 저장`; a different Korean name and single letters
    (`A` vs `B`, `A` again stable) derive different/stable ids. Unit test
    `theme_studio_prototype_named_save_ids_are_not_builtin` covers the kebab id
    `constructor`: `Object.prototype` lookups used to see the inherited
    constructor function, rewriting the name-derived slug to
    `constructor-custom` and rejecting the manual id as a built-in; now the
    name `Constructor` previews `constructor` without an error, the manual id
    `Constructor` normalizes to `constructor`, saves with that id and then
    shows the overwrite preview/label, `toString` saves as `tostring`, and the
    real built-in `Midnight-Studio` still shows
    `⚠ 저장 id로 내장 테마 id를 사용할 수 없습니다` and blocks save with
    `저장 불가: …`. Unit test
    `theme_studio_active_theme_id_restores_manual_save_id_across_reopen` covers
    `init.themeId`: built-in `midnight-studio` leaves `saveId` empty with the
    derived `midnight-studio-custom` slug and clean status; after saving with
    manual `my-theme`, a fresh worker initialized with the saved theme,
    `themeId: "my-theme"`, the stored draft and `userThemes: ["my-theme"]`
    opens clean with `my-theme` prefilled, overwrite preview/label and no
    draft-restore preview, and saves again under `my-theme`; a fresh init with
    empty storage prefills `my-theme`, shows dirty after a rename and reloads
    back to clean with `my-theme`; name-derived `themeId:
    "midnight-studio-custom"` keeps `saveId` empty; clearing the manual id
    after a manual save (draft saveId `""`) is dirty on reopen with the draft
    preview restored; missing/invalid `themeId` (`Bad_ID`, non-string) keeps
    the legacy empty `saveId` and clean state. Unit test
    `theme_studio_bundle_folder_ids_cannot_be_save_targets` covers
    `init.bundleThemes` (invalid/duplicate entries ignored): the name slug
    `hand-bundle` shows `저장 id 미리보기: hand-bundle (번들 테마 폴더 id —
    저장 불가)` with the plain `테마 저장` label, no inline ⚠ banner and live
    previews still working, while save posts no `theme-save`/`lastSavedId` and
    notices `저장 불가: 번들 테마 폴더 id에는 저장할 수 없습니다: hand-bundle
    (다른 이름을 사용하세요)`; a manual `hand-bundle` shows `⚠ 저장 id로 번들
    테마 폴더 id를 사용할 수 없습니다`, blocks previews and notices `저장 불가:
    저장 id로 번들 테마 폴더 id를 사용할 수 없습니다`; `my-theme` clears the
    error and saves; an active bundle theme (`themeId: "hand-bundle"`) keeps
    `saveId` empty, blocks save, and renaming to `Hand Bundle Copy` saves
    `hand-bundle-copy`; without `bundleThemes` the id falls back to the normal
    overwrite preview/label and saves. Unit test
    `theme_studio_custom_save_id_overrides_slug_and_validates` covers the empty
    `saveId` input (`maxLength 64`), `" My Theme "` normalizing to `my-theme`
    with overwrite preview/label from `userThemes`, `theme-save` using
    `my-theme`, keeping it through `현재 테마 불러오기` and clean status after
    save, invalid ids `-bad` / `bad-` / `bad--id` / `a` / `midnight-studio`
    showing the inline error and blocking save with `저장 불가: …`,
    `" A_B.C! "` normalizing to `a-b-c`, and clearing the input returning to
    `midnight-studio-custom`. GUI-verified with one captured frame on the
    built binary: the `기본 정보` section showed the `저장 id (선택 · 비우면
    이름에서 자동)` row (placeholder `예: my-theme (소문자·숫자·-)`, `편집`
    hint, `maxLength 64` layout) above `저장 id 미리보기:
    midnight-studio-custom` without clipping.
    GUI-verified with a 2-track fixture and a pre-existing
    `themes/midnight-studio-custom.json` (one captured frame): Theme Studio
    showed `저장 id 미리보기: midnight-studio-custom (기존 테마 덮어쓰기)` and the
    action button `덮어쓰기 저장` next to `Try on` / `현재 테마 불러오기` /
    `대비 보정` / `JSON 복사`.
    The `프리셋` section also shows the active skin snapshot from `init.skin`:
    `활성 스킨: <name> (<id>) — 색상 N개` plus a `활성 스킨 색상 가져오기`
    button (or `활성 스킨 없음 — 스킨을 선택하면 색상 팔레트를 가져올 수
    있습니다` with no button when `init.skin` is `null`; `sanitizeSkinSnapshot`
    trims id/name and treats a whitespace-only name as missing, falling back
    to the trimmed id and then `스킨`, so the line and import notice never show
    a blank name or stray padding — covered by case 5b in
    `theme_studio_imports_active_skin_palette`: id `"  glass  "`, name `"   "`
    shows `활성 스킨: glass (glass) — 색상 1개` and notice `스킨 팔레트 적용:
    glass (dark)`). `skinPaletteColors()`
    maps the skin's arbitrary tokens onto the 14 theme slots: `chromePalette`
    values win for the chrome slots, otherwise token-name candidates are
    checked (bg ← bg/background/window/base/mode/paper, panel ← panel/surface/
    paper-light/paper/mode/control, text ← text/ink/foreground/fg/cream, muted
    ← muted/ink-soft/artist/badge-text/subtle, dim ← dim/line/mode-icon/
    border-soft/border, accent ← accent/brand-orange/amber/yellow/brand-red,
    accentAlt ← accent-2/yellow/brand-red/amber, border ← border/line/
    control-border/mode-border, borderSoft ← border-soft/line/border, control
    ← control/mode/paper-light/panel, onControl ← on-control/text/ink/cream,
    panelAlt ← panel-alt, coverBg ← cover-bg/mode/screen/paper-light/panel);
    missing slots fall back to deterministic `mixHex` ratios (mode = light when
    the background luminance ≥ 0.45), `#rgb` expands to `#rrggbb`, non-hex
    values are ignored, and a skin with neither a recognizable core color nor a
    non-empty `chromePalette` returns null (`활성 스킨에서 팔레트 색상을 찾지
    못했습니다`, no preview/storage/undo entry); a skin whose theme tokens are
    only `rgba()` etc. still imports when it carries `chromePalette` (chrome
    slots come from the palette; `bg`/`borderSoft`/`coverBg` are derived);
    without a skin the button is hidden and `활성 스킨이 없습니다` is reported
    if somehow clicked. Applying pushes one undo entry, sets all 14
    colors + mode, persists the draft, live-previews and notifies `스킨 팔레트
    적용: <name> (dark|light)`; the derived preset choice then shows `사용자
    지정` and the unsaved-changes line switches to dirty. Unit test
    `theme_studio_imports_active_skin_palette` covers a Modern-like dark skin
    (direct tokens + derived panelAlt, notice `… Modern (dark)`, draft, dirty
    status, undo back to the base theme), an Odyssey-like light skin
    (paper/ink/brand-orange → light mode, coverBg from `screen`), a skin with
    `chromePalette` precedence (chrome slots win, dim/coverBg mixed), a
    `chromePalette`-only skin whose theme token is `rgba(...)` (chrome slots
    imported, derived `bg` and dark mode, notice `Glass (dark)`), an
    unrecognized-token skin (notice, no preview/storage, no undo entry) and no
    skin (button hidden, guidance text). GUI-verified with a 2-track fixture
    and the default `Modern` skin (one captured frame): the `프리셋` section
    showed `활성 스킨: Modern (modern) — 색상 21개` and the compact `활성 스킨
    색상 가져오기` button; clicking it (no further captures) wrote draft
    `{mode:"dark", colors:{accent:"#ffa42b", accentAlt:"#ff7a18",
    panel:"#121820", bg:"#121922", text:"#e9eef5", panelAlt:"#21272f", …}}`
    with the process still alive and no stderr errors.
    GUI-verified with a 2-track fixture (`actionPluginsEnabled:
    ["theme-studio"]`, built-in `Midnight Studio` active): the first view
    showed `사용자 지정` / `기본 글꼴 (비움)`; ▶ on the color preset wrapped
    from `사용자 지정` to `Nord` (`프리셋 적용: Nord`, draft bg `#2e3440`,
    accent `#88c0d0`), ▶ again applied `Dracula` (draft bg `#282a36`, accent
    `#bd93f9`), and ▶×3 on the font preset reached `Georgia + Consolas`
    (draft uiFont `Georgia`, monoFont `Consolas`, notice `글꼴 프리셋 적용:
    Georgia + Consolas`); leaving to Player and reopening Theme Studio then
    showed `Dracula` / `Georgia + Consolas` from the saved draft (not Nord /
    default); expanding `색상` and changing `강조 (accent)` to `#123456` via
    the inline editor persisted draft accent `#123456` (`실행 취소 (1)`) and
    switched the color choice to `사용자 지정` while the font choice stayed
    `Georgia + Consolas`; ▶ from that custom sentinel applied `Nord` again
    (draft bg `#2e3440` / accent `#88c0d0`, badge `실행 취소 (2)`, notice
    `프리셋 적용: Nord`). Unit test
    `theme_studio_preset_choices_follow_current_colors_and_fonts` covers a
    fresh session reopened with the Dracula + Georgia/Consolas preview theme,
    the custom sentinel with `choice_neighbor` wraps (▶ Nord / ◀ Catppuccin
    Latte), reapply/undo, and font pairs (default → partial edit custom → Inter
    + JetBrains Mono). The undo/redo button row (`실행 취소` / `다시 실행`, showing a count such as
    `실행 취소 (2)` when non-empty, up to 30 snapshots: committed edits push
    the pre-edit state, a live `input` session followed by `change` is one
    entry, presets/font presets/stripes toggle/choice/slider changes and
    reload all participate, and a new edit clears redo; `취소` on an inline
    input sends the host `cancel` event and restores the pre-edit state,
    preview and draft without touching history; undo/redo restore state,
    draft and `theme-preview` with notices `실행 취소 (남은 N)` /
    `실행 취소됨`, `다시 실행 (남은 N)` / `다시 실행됨`, or `실행 취소할
    변경이 없습니다` / `다시 실행할 변경이 없습니다`), then `테마 정보`
    (name, optional `저장 id (선택 · 비우면 이름에서 자동)` input (`saveId`,
    maxLength 64; live normalization lowercases and turns spaces/underscores/
    dots into `-`, dropping other symbols; blank means the name-derived
    `slugFor`), with a live `저장 id 미리보기: <saveId or slugFor(name)>` line
    right below it — `(이름 필요)` only while both are empty; an invalid manual
    id (`a`, `-bad`, `bad-`, `bad--id`, or a built-in id like
    `midnight-studio`) shows `⚠ 저장 id는 소문자·숫자·- 2~64자, 앞뒤/연속 - 불가`
    or `⚠ 저장 id로 내장 테마 id를 사용할 수 없습니다` (built-in id checks are
    own-property lookups, so `constructor` is an ordinary user id) and blocks `테마 저장`
    with `저장 불가: …` (a manual id lets non-ASCII-named themes use a readable
    id; a manual id owned by a bundle folder theme from `init.bundleThemes`
    shows `⚠ 저장 id로 번들 테마 폴더 id를 사용할 수 없습니다` instead; a
    name-derived slug hitting a bundle id raises no inline error — previews
    keep working — and its preview line reads `<id> (번들 테마 폴더 id — 저장
    불가)` with no overwrite marker, while `테마 저장` is blocked with `저장
    불가: 번들 테마 폴더 id에는 저장할 수 없습니다: <id> (다른 이름을
    사용하세요)` without posting `theme-save` or recording `lastSavedId`; an
    active bundle theme `init.themeId` is therefore not taken as a manual save
    id and saving it requires another saveId or a rename; saving keeps a
    manual id in the saved snapshot so `현재 테마 불러오기` restores
    it; on init, `activeThemeSaveId(init.themeId, initial)` seeds that saved
    snapshot with the active theme's manual id — `init.themeId` is kept when
    it differs from `slugFor(initial.name)` and is not a built-in/invalid id,
    `""` for built-ins and name-derived ids — so reopening or reloading a theme
    saved under a manual id keeps that id as the save target instead of
    creating a duplicate file under the name slug, and reopening right after a
    save opens clean (`변경 사항 없음`, no draft-restore preview); clearing the
    field afterwards differs from the manual id and is dirty); when the effective id is in `init.userThemes`
    the line appends ` (기존 테마 덮어쓰기)` and the action button label
    switches from `테마 저장` to `덮어쓰기 저장`; saving a new id adds it to the
    in-session map so a second save shows the overwrite label —, author, about,
    `태그 (쉼표 구분)` input (placeholder `예: dark, modern, amber (최대 5개)`)
    for up to 5 tags split on commas/newlines, trimmed, lowercased, deduplicated,
    capped at 16 chars each, with `http`-prefixed (link-looking) tags dropped —
    mirroring `palette.rs` `parse_theme` (≤ 5 tags, 1–16 chars, no
    case-insensitive `http…` prefix: `HTTP://X`, `HttpTool`, `HTTPS` are
    rejected by the host as well; covered in
    `invalid_theme_reports_actionable_error`) so the editor's output always passes the host's theme validation
    (previously up to 12 tags / 24 chars and http tags were allowed, which the
    host rejected on preview/save; covered in
    `theme_studio_tags_and_save_id_preview` including
    `crate::palette::validate_theme_file` on the saved theme and paste
    sanitizing an over-limit tag list to `["a","b","c","d","e"]`). All text
    clamps count Unicode code points (`takeChars` via `Array.from`, matching
    Rust's `chars()`), so emoji names/tags/font text are cut as whole
    characters: a 22-code-point `a` + 21 emoji name pasted intact (old
    `.slice(0, 40)` cut an emoji in half, left a lone surrogate and made the
    worker's message JSON unparseable on the host), 45 emoji cut to 40 and a
    20-emoji tag to 16 — unit test `theme_studio_emoji_text_uses_code_point_limits`
    validates the saved theme through the host parser. An explicit
    empty value is kept as `[]`,
    while older drafts without `tags` default to `["studio"]`; mode
    dark/light/system, corner
    style `기본`/`각짐 (square)`/`부드러움 (soft)`/`둥글게 (round)`, list
    stripes toggle, density choice `보통 (default)`/`촘촘히 (compact)`,
    backdrop style `단색 (solid)`/`그라데이션 (gradient)`, motion choice
    `전체 (full)`/`줄이기 (reduced)`,
    typography scale slider `글자 배율 (textScale)` over 0.85–1.2 × in 0.05
    steps and role sliders `제목 배율 (heading)` / `본문 배율 (body)` /
    `설명 배율 (caption)` over 0.8–1.3 × in 0.05 steps, and UI / monospace
    font fields that accept one family or a comma-separated fallback stack
    (normalized to `A, B`, duplicates dropped, up to 4 families of 1–48 chars
    made of Unicode letters/digits — ASCII, cased Unicode letters, Hangul,
    Kana and CJK, mirroring `char::is_alphanumeric` in `palette.rs` — plus
    space, `-`, `_`, `.`; exported as a string for one family and a JSON array
    for 2–4 like theme JSON `fonts.ui`/`fonts.mono`, with the hint `글꼴은
    쉼표로 구분해 최대 4개까지 대체 글꼴 스택으로 지정할 수 있습니다 …` under
    the fields); invalid stacks (5+ families, bad characters) or missing
    name/author block preview/save with an inline `⚠` message and notice),
    `색상` with a WCAG contrast report line (`대비 검사: 통과 (7개 조합)` or
    `⚠ 낮은 대비: label ratio/min · …` for text/panel ≥4.5, text/bg ≥4.5,
    muted/panel ≥3.0, dim/panel ≥2.2, accent/panel ≥3.0, accentAlt/panel ≥3.0
    and onControl/control ≥4.5) plus all 14 theme colors (each an
    `input color:true` swatch/hex row; typed hex is trimmed and lowercased on
    every edit so preview, draft and saved snapshot stay consistent — e.g.
    `#AABBCC` is stored as `#aabbcc` and stays clean right after saving),
    `Try on`, `테마 저장`, `현재 테마
    불러오기`, `대비 보정` (dry-runs a repair of only failing foreground
    colors toward white/black in 5% steps over two passes; when nothing needs
    fixing it posts `대비 보정: 변경 없음` with no preview/draft/history,
    otherwise it pushes one undo entry, persists the draft, previews live and
    notifies `대비 보정: N개 색상 조정 (keys…)`), `JSON 복사` (read-only:
    validates via `errorText()`, posts `{type:"copy", text:
    JSON.stringify(themeForCopy(), null, 2)}` and the notice `현재 테마 JSON을
    클립보드에 복사했습니다`; `themeForCopy()` strips default style fields —
    `corners:"default"`, `stripes:false`, `density:"default"`,
    `backdrop:"solid"`, `motion:"full"`, `textScale:1`, default role
    multipliers — keeps only non-default `widgetScales`/changed role keys and
    omits `style` entirely when nothing is non-default; an invalid state blocks
    it with `JSON 복사 불가:
    …`; no preview/persist/save and no undo entry). Validation is split:
    `themeErrorText()` covers the theme content itself (blank name →
    `테마 이름을 입력하세요`, invalid colors, invalid font stacks — all part of
    the exported theme JSON) and blocks previews/Try on/`JSON 복사` with
    `미리보기 불가: …` / `JSON 복사 불가: …`; `errorText()` adds the manual
    `saveId` error on top and drives the `⚠` banner and saving. A saveId-only
    error therefore blocks `테마 저장` only — Try on (fixed
    `theme-studio-preview` id) and JSON 복사 (no id in the JSON) still work
    while the banner keeps flagging the save id (`theme_studio_unsaved_status_
    detects_blank_name_and_invalid_color` covers the blank-name blocks;
    `theme_studio_custom_save_id_overrides_slug_and_validates` and
    `theme_studio_bundle_folder_ids_cannot_be_save_targets` cover Try on /
    copy succeeding with invalid or bundle-conflicting manual ids while save
    stays blocked), `JSON 붙여넣기` (click
    posts `{type:"clipboard-read", id:"paste-json"}`; the host's `clipboard`
    reply event calls `importClipboardTheme(value)`: empty text →
    `클립보드에 붙여넣을 JSON 텍스트가 없거나 너무 큽니다 (최대 64 KiB)`,
    malformed JSON → `JSON 붙여넣기 실패: 올바른 JSON이 아닙니다`, objects
    without `momsory:"theme"`, `version:1` and hex
    `colors.bg/panel/text/accent` → `JSON 붙여넣기 실패: momsory 테마 JSON이
    아닙니다 (momsory, version 1, colors.bg/panel/text/accent 필요)` (the
    version check matches the host parser's `version must be 1` rule before
    any draft/preview side effect). Unknown keys anywhere in the pasted JSON
    (top level, `colors`, `fonts`, `style`, `style.typeRoles`,
    `style.widgetScales`) are rejected with `JSON 붙여넣기 실패: 지원하지 않는
    필드: <path>` (e.g. `foo`, `colors.accent2`, `fonts.display`,
    `style.shadow`, `style.typeRoles.title`, `style.widgetScales.header`),
    mirroring the host's `deny_unknown_fields` before any side effect. A
    pasted theme whose font stack is invalid (e.g. 5 families or a disallowed
    character) is also rejected before any side effect with `JSON 붙여넣기 실패:
    UI 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)` / `…
    고정폭 글꼴 스택이 올바르지 않습니다 (…)` (previously the state was
    replaced and an undo entry pushed while the notice still said the paste
    failed; covered in
    `theme_studio_paste_json_from_clipboard_imports_theme`). A valid
    theme loads through
    `stateFromTheme(parsed)` as one undoable edit (`beginAction`), persists
    the draft, previews it, notifies `JSON 붙여넣기: <name>` and marks the
    state dirty; when the JSON has the four core colors (`bg`/`panel`/
    `text`/`accent`) but omits secondary slots, `colorsFromTheme()` derives them
    with the same `mixHex` ratios as `palette.rs` (`panelAlt` 7% panel→text,
    `border` 16%, `borderSoft` 9%, `muted` 36% text→panel, `dim` 56%,
    `accentAlt` 10% accent→panel, `control` = `panelAlt`, `onControl` =
    `text`, `coverBg` 50% panel→bg, `glow` = `accent`; explicit secondary
    colors win and are lowercased), instead of the editor's default palette;
    other missing fields fall back to `sanitizeState` defaults), plus a summary line
    (`미리보기 N회 · 색상 14개 · 모서리 <corners> [· 줄무늬] [· 밀도 compact]
    [· 배경 gradient] [· 모션 reduced] [· 글자 <scale>×] [· 역할 제목 <h>× ·
    본문 <b>× · 설명 <c>×] [· 위젯 <changed widgets: 사이드바 1.15× ·
    재생목록 1.1× · 플레이어 1.05× · 페이지 1.05×>] [· 마지막 저장 id: …]`).
    Below the summary the page shows an unsaved-changes line derived on every
    render (`isDirty()`): `변경 사항 없음 (현재 테마와 같음)` (muted) when the
    state equals the saved/active snapshot (`savedSnapshot` from `initial` at
    init, refreshed after `테마 저장`; `dirtySnapshot` deep-copies the raw
    state — it deliberately does **not** run `sanitizeState()`, so an
    intentionally blank name/author or a half-typed invalid color cannot be
    replaced by its default and hidden — and only normalizes the `about`
    fallback themeFrom fills, so saving with a blank description stays clean),
    or the
    non-muted `● 저장되지 않은 변경 사항 있음` after any edit / preset /
    slider / reload difference; undo back to the saved state or `현재 테마
    불러오기` returns it to clean, and reopening the page with a stored draft
    that differs from the active theme opens dirty. GUI-verified with a
    2-track `Theme Studio` fixture (two captured frames): the initial
    `미리보기 · 저장` section showed `변경 사항 없음 (현재 테마와 같음)`;
    applying the Nord preset (draft bg `#2e3440`, `프리셋 적용: Nord`, `실행
    취소 (1)`) switched the line to `● 저장되지 않은 변경 사항 있음`, and
    `테마 저장` wrote `themes/midnight-studio-custom.json` (`activeTheme:
    midnight-studio-custom`). Unit test
    `theme_studio_unsaved_status_tracks_edits_save_reload_and_draft` covers
    init/clean, edit/dirty, undo/clean, save with blank about/clean,
    reload/clean, undo after a later preset/clean, and reopening with a
    differing draft (dirty) then reload (clean). Unit test
    `theme_studio_unsaved_status_detects_blank_name_and_invalid_color` starts
    from the default-name/author/color state (`My Studio Theme` / `momsory` /
    bg `#0c1117`) and verifies that clearing the name (`(이름 필요)` preview)
    or author, or typing invalid bg `zzz` (with the `⚠ 색상 형식 오류 (#rrggbb):
    bg` banner) all switch the line to `● 저장되지 않은 변경 사항 있음`, while
    undo restores `변경 사항 없음` (and a valid bg edit behaves the same).
    This is a logic-only change in the embedded JS, covered by the Boa worker
    tests above (no GUI run/captures for this fix). Unit test
    `theme_studio_uppercase_color_input_normalizes_and_saves_clean` covers
    `#AABBCC` / ` #112233 ` / `#ABCDEF` inputs storing lowercase in input,
    preview and draft, saving that state clean (previously the uppercase state
    differed from the lowercased saved snapshot and stayed dirty), reloading
    clean, and invalid `#GGGGGG` showing the lowercase error banner with no
    preview (logic-only, no GUI run).
    Opening the page with a saved draft that differs from the active theme
    also restores the draft preview: after `postUi()` the init handler sends a
    `theme-preview` (id `theme-studio-preview`) carrying `themeFrom()` without
    incrementing `previews` (the summary stays `미리보기 0회`), so the window
    immediately matches the controls and the dirty line; a draft equal to the
    active theme (or no draft) sends no preview, and leaving the page without
    saving still drops the preview and restores the active theme. Unit test
    `theme_studio_reopening_with_different_draft_restores_preview` covers a
    Dracula + Georgia + widget-scale draft reopened on the base theme (UI tree
    first, then `theme-studio-preview` with draft colors/fonts/style,
    `미리보기 0회`, dirty), `현재 테마 불러오기` re-previewing the base theme
    (`미리보기 1회`, clean) and a no-op draft equal to the active theme opening
    clean with no preview. GUI-verified with a 2-track fixture (one captured
    frame): applying Nord then Dracula (`실행 취소 (2)`, draft bg `#282a36`,
    accent `#bd93f9`), leaving to Player (orange Midnight Studio restored:
    `activeTheme: midnight-studio`) and reopening Theme Studio immediately
    rendered the purple Dracula draft chrome from the restored preview while
    the draft stayed unsaved (`activeTheme` unchanged).
    The page groups its controls into five collapsible `section` cards:
    `프리셋` (id `presets`, expanded), `기본 정보` (`info`, expanded), `스타일`
    (`style`, collapsed by default, with dividers between the layout choices
    and the typography sliders, between the role sliders and the widget
    sliders, and before the font inputs), `색상` (`colors`, collapsed)
    and `미리보기 · 저장` (`actions`, expanded with the action row, summary
    line and unsaved-changes line), so the initial view fits the presets,
    basic info and action buttons
    with far less scrolling. GUI-verified with a 2-track fixture and
    `actionPluginsEnabled: ["theme-studio"]`: the first view showed `프리셋`
    and `기본 정보` expanded, `스타일`/`색상` collapsed with `펼치기`, and
    `미리보기 · 저장` with `Try on`/`테마 저장`/`현재 테마 불러오기`/`대비
    보정` all visible; expanding `스타일` revealed corners, stripes, density,
    backdrop, motion, the dividers, the textScale/role sliders, the
    sidebar/playlist/player/pages widget sliders and font inputs;
    clicking `목록 줄무늬` switched it to `켜짐` (`draft.stripes: true`,
    summary `· 줄무늬`, `실행 취소 (1)`); expanding `색상` showed `대비 검사:
    통과 (7개 조합)` and the 14 swatch rows; stepping `색상 프리셋` ▶ to
    Dracula re-rendered the purple theme and both `스타일` and `색상` stayed
    expanded across the plugin's tree rebuild (`실행 취소 (2)`, `미리보기
    2회`); clicking the `강조 (accent)` row opened the inline editor with
    `적용`/`취소` and `취소` closed it without changing `#bd93f9`; switching to
    Player and reopening Theme Studio kept the host override so `색상` was
    still expanded; `테마 저장` wrote `themes/midnight-studio-custom.json`
    (`name: "Midnight Studio"`, accent `#bd93f9`, tags `dark/modern/amber`,
    `style.stripes: true`) and showed `플러그인 테마 저장: Midnight Studio
    (midnight-studio-custom) → …`. Unit tests parse `section`/`divider` nodes
    (valid shapes, default-expanded, title/id/children limits, nesting depth)
    and cover `SectionCollapseState` defaults, toggling, title renames with an
    explicit id, title-keyed sections and plugin-id isolation. It
    starts from `init.theme` (current palette exported as theme JSON, including
    `style` when non-default) unless a saved draft exists in `init.storage`;
    every edit persists the draft via `storage-set`
    (`<config>/plugin-storage/theme-studio.json`), valid color/font/mode/style
    edits and `Try on` send live `theme-preview` (`theme-studio-preview`), and
    `테마 저장` derives a kebab id from the name (`slugFor`; names whose ASCII
    slug has fewer than 2 characters — Korean/non-ASCII names and single
    letters — fall back to `studio-theme-<fnv1a-32 base36 of name>`, which is
    deterministic per name, so re-renders/re-saves keep the same id and the
    overwrite warning works instead of a time suffix minting a new file each
    time; the five embedded ids
    `midnight-studio` / `odyssey-paper` / `matcha-grove` / `neon-harbor` /
    `ember-slate` are mapped to `<id>-custom` so a saved plugin theme never
    collides with a built-in), saves via `theme-save` and records
    `lastSavedId` (the saved snapshot becomes `initial`, so `현재 테마
    불러오기` restores the last saved theme and re-previews it). The host
    separately rejects any `theme-save` whose id is a built-in theme
    (`내장 테마 id에는 저장할 수 없습니다: <id> (다른 이름을 사용하세요)`)
    because built-in ids win in `load_themes` and would silently shadow the
    plugin's `<themes>/<id>.json`. GUI verified with fixture config
    pre-enabling the built-in: sidebar gained `Theme Studio`; the page header
    showed `PLUGIN PAGE · Theme Studio · Theme Studio · theme-studio` with
    `looks` + `storage` chips, name `Midnight Studio`, author `momsory`, mode
    `다크`, 14 color rows starting `#0c1117`…; renaming to `Studio Test` and
    changing `배경` to `#1a1030` updated the draft file with
    `{draft:{name:"Studio Test", colors:{bg:"#1a1030", …}}, lastSavedId:""}`
    and live-previewed the new background (`미리보기 2회 · 색상 14개`);
    `테마 저장` wrote `themes/studio-test.json` (`name: "Studio Test"`,
    `author: "momsory"`, `mode: "dark"`, 14 colors, `tags:["studio"]`),
    showed `플러그인 테마 저장: Studio Test (studio-test) → …` and persisted
    `lastSavedId: "studio-test"`. Style controls were GUI-verified in a second
    fixture (2 folders / 4 tracks, clean theme/storage dirs, built-in `midnight-studio`
    active): `모서리` → `각짐 (square)` and `목록 줄무늬 (stripes)` → `켜짐`
    produced summary `미리보기 2회 · 색상 14개 · 모서리 square · 줄무늬`, saved
    the draft (`corners:"square"`, `stripes:true`) and visibly changed the
    live preview (square sidebar search box / skin card / buttons, alternating
    banded library rows); keeping the name `Midnight Studio` derived
    `midnight-studio-custom`, `테마 저장` wrote
    `themes/midnight-studio-custom.json` (`"style":{"corners":"square",
    "stripes":true}`, 14 colors), showed `플러그인 테마 저장: Midnight Studio
    (midnight-studio-custom) → …`, recorded `lastSavedId:
    "midnight-studio-custom"`, set `gpui-state.json` `activeTheme:
    "midnight-studio-custom"`, and Theme Gallery showed `저장된 테마: Midnight
    Studio (midnight-studio-custom) — …`; after an app restart the custom theme
    stayed active (square corners, striped library and playlist rows) and
    Theme Studio reopened with `각짐 (square)` / `켜짐`, changing to
    `부드러움 (soft)` saved draft `corners:"soft"`, then `현재 테마 불러오기`
    restored draft `corners:"square"`, `stripes:true`, previewed it again
    (`미리보기 2회 · 색상 14개 · 모서리 square · 줄무늬 · 마지막 저장 id:
    midnight-studio-custom`) and showed `현재 테마를 다시 불러왔습니다`.
    Typography scale was GUI-verified in a third fixture (2 folders / 4 tracks,
    clean theme/storage dirs): Theme Studio showed `글자 배율 (textScale)` at
    `1 ×`; stepping ▶ raised it to `1.2 ×` (▶ disabled at the max) and visibly
    enlarged text across the sidebar, page header and Theme Studio page
    (summary `미리보기 4회 · 색상 14개 · 모서리 default · 글자 1.2×`); after
    renaming to `Scale Studio`, `테마 저장` wrote `themes/scale-studio.json`
    with `"style":{"corners":"default","textScale":1.2}` and 14 colors,
    persisted `lastSavedId: "scale-studio"` and `gpui-state.json`
    `activeTheme: "scale-studio"`, and Player / Theme Gallery showed the
    larger type (`저장된 테마: Scale Studio (scale-studio)`); after a restart
    the theme stayed active and Theme Studio reopened with `Scale Studio` /
    `1.2 ×` from the saved draft; stepping ◀ down to `0.85 ×` (◀ disabled at
    the min) shrank all text and saved draft `textScale:0.85` (`미리보기 7회 ·
    색상 14개 · 모서리 default · 글자 0.85× · 마지막 저장 id: scale-studio`),
    and `현재 테마 불러오기` restored draft `textScale:1.2`, re-previewed the
    1.2× theme and showed `현재 테마를 다시 불러왔습니다`.
    Backdrop style was GUI-verified in a fourth fixture (2 folders / 4 tracks,
    clean theme/storage dirs): `배경 스타일 (backdrop)` started at `단색
    (solid)`; ▶ switched it to `그라데이션 (gradient)`, saved draft
    `backdrop:"gradient"`, rendered the 135° navy→warm gradient in the Theme
    Studio gutter/root background and summary `미리보기 1회 · 색상 14개 ·
    모서리 default · 배경 gradient`; after renaming to `Aurora Studio`,
    `테마 저장` wrote `themes/aurora-studio.json` with
    `"style":{"corners":"default","backdrop":"gradient"}` and 14 colors,
    persisted `lastSavedId: "aurora-studio"` and `gpui-state.json`
    `activeTheme: "aurora-studio"`; Theme Gallery showed `저장된 테마: Aurora
    Studio (aurora-studio)` over the gradient backdrop and Player showed the
    warm tint in the panel gutters; after a restart Theme Studio reopened with
    `Aurora Studio` / `그라데이션 (gradient)` from the saved draft; switching
    to `단색 (solid)` removed the gradient from the gutter and saved draft
    `backdrop:"solid"` (`미리보기 1회 · 색상 14개 · 모서리 default · 마지막
    저장 id: aurora-studio`), and `현재 테마 불러오기` restored draft
    `backdrop:"gradient"`, re-previewed the gradient and showed `현재 테마를
    다시 불러왔습니다` (summary `미리보기 2회 · 색상 14개 · 모서리 default ·
    배경 gradient · 마지막 저장 id: aurora-studio`).
    Color presets were GUI-verified in a fifth fixture (2 folders / 4 tracks,
    clean theme/storage dirs, built-in `midnight-studio` active): the page
    showed `색상 프리셋` / `프리셋` at `Nord`; one ▶ selected `Dracula` and
    recolored the whole window live (draft `mode:"dark"`, `bg:#282a36`,
    `panel:#343746`, `panelAlt:#424552`, `text:#f8f8f2`, `accent:#bd93f9`,
    `accentAlt:#ff79c6`, `muted:#b1b3b4`, 14 colors, notice `프리셋 적용:
    Dracula`); seven more ▶ clicks reached `Catppuccin Latte` and switched
    the whole window to light (draft `mode:"light"`, `bg:#eff1f5`,
    `panel:#e6e9ef`, `panelAlt:#dbdee6`, `text:#4c4f69`, `accent:#8839ef`,
    `accentAlt:#ea76cb`, `muted:#838699`, notice `프리셋 적용: Catppuccin
    Latte`); renaming to `Latte Studio` and `테마 저장` wrote
    `themes/latte-studio.json` (`name:"Latte Studio"`, `mode:"light"`, those
    14 colors, no `style` because all style options were default), persisted
    `lastSavedId:"latte-studio"` and `activeTheme:"latte-studio"`. After the
    light-theme appearance fallback below was built, restarting with this
    saved theme showed the light chrome across the sidebar, queue panel and
    navigation with readable dark list text (the player stage itself keeps its
    own skin colors; see the scope boundary).
    Font presets were GUI-verified in a sixth fixture (2 folders / 4 tracks,
    clean theme/storage dirs): `프리셋` showed `색상 프리셋` = `Nord` and
    `글꼴 프리셋` = `기본 글꼴 (비움)`; three ▶ clicks on `글꼴 프리셋`
    selected `Georgia + Consolas`, switched the whole window's Latin UI text
    to Georgia serif (Korean glyphs fell back to the system font), showed
    toast `글꼴 프리셋 적용: Georgia + Consolas` and saved draft
    `uiFont:"Georgia"`, `monoFont:"Consolas"`; three ◀ clicks returned to
    `기본 글꼴 (비움)`, restored the Segoe UI look, showed `글꼴 프리셋 적용:
    기본 글꼴 (비움)` and cleared draft `uiFont:""`, `monoFont:""`.
    Undo/redo and cancel were GUI-verified in a seventh fixture (2 folders /
    4 tracks, clean theme/storage dirs): the page showed `실행 취소` / `다시
    실행`; opening `이름` (Midnight Studio), typing `Scratch` without Enter
    left the draft file unwritten, and clicking `취소` closed the editor,
    restored `Midnight Studio` in the row and persisted draft `name:"Midnight
    Studio"` with the undo button still `실행 취소` (no history entry);
    reopening `이름`, typing `Undo Test` and clicking `적용` persisted draft
    `name:"Undo Test"` and changed the buttons to `실행 취소 (1)` / `다시
    실행`; clicking `실행 취소 (1)` restored `Midnight Studio` in the row and
    draft (`name:"Midnight Studio"`), showed toast `실행 취소됨` and buttons
    `실행 취소` / `다시 실행 (1)`; clicking `다시 실행 (1)` restored `Undo
    Test`, persisted draft `name:"Undo Test"`, showed toast `다시 실행됨` and
    buttons `실행 취소 (1)` / `다시 실행`.
    Density was GUI-verified in an eighth fixture (2 folders / 4 tracks, clean
    theme/storage dirs): after scrolling, `배치 밀도 (density)` showed `보통
    (default)`; one ▶ selected `촘촘히 (compact)`, saved draft
    `density:"compact"` (`실행 취소 (1)` appeared), visibly tightened the
    sidebar nav rows, library rows, Theme Studio card paddings/gaps and page
    footer (summary `미리보기 1회 · 색상 14개 · 모서리 default · 밀도
    compact`), and `테마 저장` (name unchanged `Midnight Studio`) derived
    `midnight-studio-custom`, wrote
    `themes/midnight-studio-custom.json` with
    `"style":{"corners":"default","density":"compact"}` and 14 colors,
    persisted `lastSavedId`/`activeTheme: "midnight-studio-custom"` and
    showed `플러그인 테마 저장: Midnight Studio (midnight-studio-custom) → …`;
    Player and Theme Gallery rendered tighter with no clipped content, and a
    restart with that theme kept the compact sidebar, player, queue and
    Theme Gallery layout.
    Per-role typography multipliers were GUI-verified in a ninth fixture (2
    folders / 4 tracks, clean theme/storage dirs): after scrolling,
    `제목 배율 (heading)`, `본문 배율 (body)` and `설명 배율 (caption)` all
    showed `1 ×`; four ▶ clicks on `제목 배율` took it to `1.2 ×` (undo button
    `실행 취소 (4)`), visibly enlarging page headings such as `테마 정보` and
    `색상`, and four ◀ clicks on `설명 배율` took it to `0.8 ×` (◀ disabled),
    shrinking labels/captions and the footer while body text kept its size;
    the buttons/sliders stayed readable and unclipped (`최종 요약: 미리보기
    8회 · 색상 14개 · 모서리 default · 역할 제목 1.2× · 본문 1× · 설명
    0.8×`); `테마 저장` (name `Midnight Studio`) wrote
    `themes/midnight-studio-custom.json` with
    `"style":{"corners":"default","typeRoles":{"heading":1.2,"caption":0.8}}`
    (body omitted at default 1.0) and 14 colors, persisted draft
    `roleHeading:1.2`, `roleBody:1`, `roleCaption:0.8`, `lastSavedId` and
    `activeTheme: "midnight-studio-custom"`.
    Motion style was GUI-verified in a tenth fixture (2 folders / 4 tracks,
    clean theme/storage dirs): `모션 (motion)` showed `전체 (full)`; one ▶
    selected `줄이기 (reduced)`, saved draft `motion:"reduced"`, made the undo
    button `실행 취소 (1)`, and after scrolling to the footer the summary read
    `미리보기 0회 · 색상 14개 · 모서리 default · 모션 reduced`; `테마 저장`
    wrote `themes/midnight-studio-custom.json` with
    `"style":{"corners":"default","motion":"reduced"}` and 14 colors,
    persisted `lastSavedId`/`activeTheme: "midnight-studio-custom"` and draft
    `motion:"reduced"`. Switching Player ↔ Theme Studio (and the save notice)
    stayed fully functional in both full and reduced modes; the one-shot fades
    (view 220 ms, toast 200 ms) complete well before the 250 ms click-settle
    used for screenshots, so the captured frames show the settled opacity-1
    layout in both modes.
    Contrast checking was GUI-verified in an eleventh fixture (2 folders, a
    local `low-contrast.json` theme with panel/text `#101010`/`#555555` etc.
    active via `gpui-state.json`, Theme Studio enabled): the `색상` section
    showed `⚠ 낮은 대비: 글자/패널 2.55/4.5 · 글자/배경 2.55/4.5 · 보조
    글자/패널 1.95/3.0 · 희미한 글자/패널 1.51/2.2 · 강조/패널 1.51/3.0 ·
    강조 2/패널 1.51/3.0 · 컨트롤 글자/컨트롤 1.00/4.5`; clicking `대비 보정`
    showed toast `대비 보정: 6개 색상 조정 (text, muted, dim, accent,
    accentAlt, onControl)`, previewed lighter readable colors across the
    window, saved draft `text:#808080`, `muted:#606060`, `dim:#525252`,
    `accent/accentAlt:#666666`, `onControl:#7c7c7c` (panel/control `#101010`
    unchanged, summary `미리보기 1회 · 색상 14개 · 모서리 default`), and the
    section heading updated to `대비 검사: 통과 (7개 조합)`.
    Tags and the save-id preview were GUI-verified in a twelfth fixture (2
    folders / 4 tracks, clean theme/storage dirs, built-in `midnight-studio`
    active): `테마 정보` showed `이름` `Midnight Studio`, `저장 id 미리보기:
    midnight-studio-custom` and `태그 (쉼표 구분)` `dark, modern, amber`;
    editing the tags to `Aurora, Dark, aurora, studio` persisted draft tags
    `["aurora","dark","studio"]`, re-rendered the row as `aurora, dark,
    studio` and showed `실행 취소 (1)`; renaming to `Aurora Nights` persisted
    draft `name:"Aurora Nights"`, changed the preview to `저장 id 미리보기:
    aurora-nights` and showed `실행 취소 (2)`; `테마 저장` wrote
    `themes/aurora-nights.json` with `name:"Aurora Nights"`, `tags:["aurora",
    "dark","studio"]` and 14 colors (no `style` — all defaults), persisted
    `lastSavedId`/`activeTheme: "aurora-nights"` and showed the save notice.
    Unit tests verify the built-in manifest parses as a `tool` with the
    `studio` place and both capabilities;
    `theme_studio_page_edits_style_and_avoids_builtin_theme_ids` drives the
    real `plugins/theme-studio/main.js` in a `PageWorker` (init from a styled
    theme with `density:"compact"` / `textScale:1.05` / `backdrop:"gradient"`
    → density/gradient choices and slider 1.05, corner change →
    preview/storage, stripes toggle, textScale change to 1.15, backdrop change
    to `solid`, density change to `default`, save id
    `midnight-studio-custom`, reload restoring the last saved snapshot
    including `textScale:1.15`, `backdrop:"solid"` and `density:"default"`), and
    `theme_studio_presets_apply_palette_modes_and_keep_content` checks the
    9-option preset choice (`nord` … `catppuccin-latte`), Dracula's 14
    colors/mode with preserved name/about/fonts/style, the notice/storage/UI
    updates, light Catppuccin Latte's mode switch and a save carrying the
    light colors with the preserved fonts/style; and
    `theme_studio_font_presets_apply_and_clear_fonts` checks the 9-option
    `fontPreset` choice (default + 8 pairs), Georgia + Consolas preview/
    storage/notice/save, and the default preset clearing both fonts so
    `themeFrom` omits `fonts`; and
    `theme_studio_undo_redo_and_cancel_restore_live_edits` checks live
    `input` → `cancel` restoring preview/draft without a history entry,
    input+change + stripes toggle + textScale change as three entries, undo
    ×3 / redo ×3 restoring state/preview/draft with button labels and notices,
    empty-stack notices, and a new edit clearing the redo stack; and
    `theme_studio_role_sliders_preview_store_save_and_undo` checks the three
    role sliders' initial values/ranges (0.8–1.3 step 0.05), heading/caption/
    body changes updating `theme-preview` and draft `roleHeading`/`roleBody`/
    `roleCaption`, `typeRoles` export on save, and undo restoring the previous
    body value; `theme_studio_motion_choice_previews_and_saves` checks the
    two-option `motion` choice (init `reduced`), `reduced → full → reduced`
    previews and draft updates, and `style.motion` in `theme-save`; and
    `theme_studio_contrast_check_and_fix` checks the low-contrast warning
    listing, the `대비 보정` preview/draft/notice with all seven WCAG ratios
    passing afterward, the `대비 보정: 변경 없음` no-op (no preview/storage),
    and undo restoring the original low-contrast colors and warning; and
    `theme_studio_tags_and_save_id_preview` checks normalized init tags, the
    comma-list tags input re-render, the derived save-id preview updating on
    rename, tags/name reaching `theme-preview` and `theme-save`, and clearing
    tags to an explicit empty list
  - **Skin Maker**: the sidebar `Skin Maker` row opens a full-window editor
    (library sidebar hidden) that starts from the active skin (built-in /
    Modern skins open as an editable copy, user skins open in place so saving
    updates the same skin, matching Tauri `onMount`):
    - left layer tree (containers indented) + 50-step undo/redo and draft reset;
      the panel header also holds `템플릿으로 새로 만들기` and a `스킨 불러오기`
      `◀` / `▶` cycle row over `state.skins` (`default` / Modern maps to the
      hidden `modern` template as an editable copy, embedded built-ins load as
      copies, user skins load in place; draft, assets, selection, history and
      zoom/pan reset like the web `loadBundleIntoDraft`, notices `템플릿을
      복사했습니다…` / `Modern 기본 스킨을 편집용 복사본(Modern Copy)으로
      불러왔습니다…` / `'이름' 불러옴 — 편집 후 저장하면 같은 스킨이
      업데이트됩니다.`; the cycle label highlights the source skin including
      `-copy` / `-copy-N` drafts). GUI verified: `▶` loaded `Odyssey Synth
      복사본` (`odyssey-copy`, 46요소, cycle label `Odyssey Synth`), `▶` again
      wrapped to Modern (`modern-copy`, Modern notice), `템플릿으로 새로
      만들기` reset to the Modern copy; saving the copy created and activated
      the user skin `modern-copy` and reopening the editor kept `modern-copy` /
      `Modern 복사본` in place (cycle label `Modern 복사본`), and cycling from
      Odyssey to it showed `'Modern 복사본' 불러옴 — …`; footer holds the skin **name** and **id** inputs (both edits are undoable,
      see below), element add buttons
      (`+ Text`, `+ Image`, `+ Box`, `+ Button` when the skin has resources;
      added into the selected Container or at the root, with unique ids and
      defaults clamped inside the parent) and the save caption
    - center live preview drawn by the same `SkinRenderer`, with a draggable
      accent selection outline: drag inside the outline to **move** the element
      and drag the bottom-right handle to **resize** it (clamped to the parent
      bounds, 1 px steps, each gesture is one undo step); a full-window drag
      overlay captures the pointer while dragging
    - right inspector: an **요소 ID** input (validates lowercase/digits/hyphen,
      unique across the skin, live-renames the selected element),
      `▲ 앞으로` / `▼ 뒤로` layer order buttons, `삭제` and `복제` (clones the
      element — or a whole container subtree with fresh unique child ids — right
      after the original, nudged +8/+8 px inside its parent); `X/Y/W/H` ±1 px
      nudges; for `Text` free-form `표시 텍스트` (`text`) and `대체 텍스트`
      (`fallback`) inputs plus text binding, font token, per-element font size
      (±1 px, clears back to token), color token, text-align cycle and
      uppercase toggle; button action/resource cycles; image resource cycle,
      flat color token cycle and the Image extras bullet below
    - **Image 속성** (Tauri Image inspector extras): `재생 중 색` /
      `일시정지 색` cycle rows over `(기본 색)` + theme color tokens
      (`cycle_optional_token`: `None` → first token → … → last token → `None`,
      backward wraps to the last token); `표시 조건 (불리언 바인딩)` cycles
      `(항상 표시)` + `skin_core::bindings::BOOLEAN_BINDINGS` into
      `visibleWhen`; `불투명도` steps ±0.05 in 0–1 (default 1) and
      `라운드 (px)` steps ±1 px in 0–500 (default 0) via
      `step_optional_bounded`; `9-slice L/T/R/B (px)` rows step each inset
      side ±1 px (0–4000, rounded) into `inset` and clear it back to `None`
      when all four are zero (`step_image_inset`). Each change is one undo
      step, rebuilds the preview and is a no-op at bounds/unset defaults. GUI
      verified on Modern's `background` (`card-bg`): set `재생 중 색` and
      `일시정지 색` to `accent`, `표시 조건` to `player.playing` (the canvas
      background disappeared while stopped, confirming live preview),
      `불투명도` to `0.95`, `라운드` to `1 px`, and stepped the inset rows
      (`L=1 px`, `R=1 px`, `B=1 px`, `T=0 px`); `복사본으로 저장` wrote
      `skins/modern-copy/skin.json` with `colorPlaying: "accent"`,
      `colorPaused: "accent"`, `visibleWhen: "player.playing"`,
      `opacity: 0.95`, `radius: 1`, `inset: [1,0,1,1]`. Unit test covers
      optional token cycling/wrapping/unknown/empty lists, bounded numeric
      no-op/wrap rules and inset step/clear/no-op cases
    - **앵커 · 컨테이너 옵션 · 크기 조절 재배치** (Tauri `toggleAnchor` /
      `setContainerClip` / `setOptionalNumber(radius)` / resize `resizeChildren`):
      every selected element gets an `앵커 — 부모 크기가 바뀔 때 자식
      고정/늘이기 (모두 끄면 가운데)` row with `왼쪽` / `위` / `오른쪽` /
      `아래` toggle buttons (active filled accent), normalized to `[left, top,
      right, bottom]` order, default `left+top` stored as the canonical omitted
      anchor, one undo step, live preview rebuild, and the web summary line
      (`왼쪽 고정 · 위 고정`, `가로 늘이기 · 위 고정`, `오른쪽 고정 · 아래
      고정`, `가로 가운데 · 세로 가운데`, …). `Container` elements additionally
      show `자르기 (clip): 켜짐/꺼짐` (turning it on clears `clip`, off stores
      `false`; one undo step) and a `모서리 라운드 (px)` ±1 cycle row (0–500,
      rounded, one undo step) next to the child count. Dragging a container's
      resize handle now re-flows its children by their anchors: children are
      restored from a drag-start snapshot, passed through
      `skin_core::layout::resize_children` from the authored size to the new
      size, then clamped with `clamp_children_to_bounds` — no cumulative drift,
      and the drag-start undo snapshot restores container + children in one
      Undo. GUI verified on Modern: added a Box (`container-1`, [16,16,200,90]),
      toggled clip off (`꺼짐`) and stepped radius `8 px` → `10 px`; added a
      Text child (`text-1`, [8,8,160,26] in `container-1`) and toggled its
      anchors to right+bottom (summary `오른쪽 고정 · 아래 고정`); resized
      `container-1` from 200×90 to 300×120 via the canvas handle and selected
      `text-1`: rect became `108/38/160/26` with hint `컨테이너 'container-1'
      기준 상대 좌표 (300×120)`; one Undo restored container 200×90 and child
      `8/8/160/26`. Unit test covers canonical toggle/normalize/summary edges
      (including centered/all-off), default anchor round-trip, per-variant
      anchor writes and `responsive_skin_size` (responsive stretch/floor and
      fixed skins)
    - **스킨 정보 섹션** (Tauri inspector "스킨 정보", shown with or without a
      selected element at the bottom of the inspector): `작성자` / `설명`
      inputs trimmed on every change, empty clears the metadata to `None`
      (omitted from saved canonical JSON), each typing session coalesced into
      one undo step like the name/id inputs; `너비 (px)` / `높이 (px)` cycle
      rows (±10 px, rounded, width 120–4000 / height 60–4000) re-flow
      top-level elements through `resize_skin_draft` (`skin_core::layout::
      resize_children` by anchors, then `clamp_children_to_bounds`), rebuild
      the preview and record one undo step; `늘리기 (responsive): 켜짐/꺼짐`
      toggles the saved `responsive` flag (default on, off writes
      `responsive: false`, one undo step) with the web hint that the editing
      canvas always uses the authored size. GUI verified on Modern: scrolled
      the inspector to `스킨 정보` (`momsory` author and template description
      prefilled), replaced author with `  Mobs  ` and description with
      `  테스트 스킨 설명  ` (inputs showed trimmed `Mobs` / `테스트 스킨 설명`),
      stepped width `768 px` → `778 px` and height `281 px` → `291 px`,
      toggled responsive to `꺼짐`, and `복사본으로 저장` wrote
      `skins/modern-copy/skin.json` with `author: "Mobs"`,
      `description: "테스트 스킨 설명"`, `size: {width: 778, height: 291}` and
      `responsive: false` (the stretched background anchored to all edges
      re-flowed to `[0,0,778,291]`). Unit test covers metadata trimming/empty
      clearing, dimension rounding/clamps and anchored re-flow + clamping on
      skin resize
    - **컨테이너로 이동 / 부모 표시** (Tauri `moveSelectedTo` / `containerTargets`):
      the inspector header shows a `↳ <부모 컨테이너>` pill for nested elements
      and the rect section shows the coordinate hint (`컨테이너 'id' 기준 상대
      좌표 (W×H)` or `스킨 기준 좌표 (W×H)`); the `컨테이너로 이동` cycle row
      (root `최상위 (스킨)` + every container in draw order, excluding the
      selected element and its descendants) moves the selected element while
      keeping its absolute position where it fits and clamping the rect into
      the new parent (`clampMove`: min 8 px, oversized shrinks to the parent);
      a moved container also re-clamps its children recursively
      (`clampRectToBounds`). Self/descendant and non-container targets are
      rejected; the move internal to the same parent is a no-op; one undo step,
      preview rebuilt, notice `요소 이동: id → 최상위 (스킨)` /
      `요소 이동: id → 컨테이너 'target'`. GUI verified on Modern: added a Box
      (`container-1`) and a Text (`text-1`, rect 8,8 inside it), inspector
      showed `↳ container-1` and `컨테이너 'container-1' 기준 상대 좌표
      (200×90)`; `▶` moved it to the root (notice `요소 이동: text-1 → 최상위
      (스킨)`, pill gone, `스킨 기준 좌표 (768×281)`, X/Y 24/24 = absolute
      position kept); from the root `◀` wrapped to `container-1` (notice
      `요소 이동: text-1 → 컨테이너 'container-1'`, pill/hint back, X/Y 8/8);
      undo restored the root placement (X/Y 24/24). Unit test covers target
      listing/depth labels/self-subtree exclusion, absolute-position keeping,
      clamping/shrinking, container child re-clamp and invalid targets
    - **드래그로 컨테이너에 놓기** (Tauri `findDropTarget` / `dropTargetId`):
      while dragging a single element on the canvas, the pointer is converted
      to skin coordinates (canvas bounds recorded from `on_children_prepainted`
      in window space, divided by the zoom) and hit-tested against every other
      container: the deepest container under the pointer wins, same-depth ties
      prefer the smaller area, the dragged element's own subtree is excluded,
      and hitting its current parent or empty root space yields no target. A
      hovered target shows the accent chip `놓으면 '<id>' 컨테이너로 이동` on the
      canvas and highlights the target row in the layer list; releasing the
      drag reparents through `move_element_to_parent` (absolute position kept,
      clamped into the new parent, moved container children re-clamped) without
      pushing another undo snapshot, so one Undo restores the original parent
      and rect (matching Tauri's drag gesture history). Multi-element drags
      never reparent. GUI verified on Modern: added a Box (`container-1`,
      [16,16,200,90]), selected the root `title` Text (159/65/362/31) and
      dragged it from canvas (650,225) to (300,200) inside `container-1`; the
      mid-drag screenshot showed `놓으면 'container-1' 컨테이너로 이동`, and the
      drop showed the `↳ container-1` pill, hint `컨테이너 'container-1' 기준
      상대 좌표 (200×90)`, rect `0/24/200/31` (width shrunk from 362 to 200),
      notice `요소 이동: title → 컨테이너 'container-1'` and the layer list
      reordered; a single Undo restored root rect `159/65/362/31` and removed
      the parent pill. Unit test covers deepest/smallest precedence, current
      parent and own-subtree exclusion and root-element targeting
    - **Undoable text inputs**: the skin name, skin id, 작성자/설명, 요소 ID and
      Text `text`/`fallback` inputs are part of the undo stack. Each typing session
      is coalesced into **one** undo step (`EditorInputSession`: the first real
      change pushes a draft snapshot, later keystrokes in the same field are
      folded into it; blur, Enter, selecting another element, undo/redo or any
      other undoable edit ends the session). Invalid/duplicate element ids and
      unchanged values record nothing; undoing an element-id rename clears the
      selection when the restored draft lacks the selected id (so the inspector
      falls back to the theme/resource sections and the layer list shows the old
      id again). Verified on Modern: typed `Hello` into `format-badge` fallback
      (canvas badge showed `HELLO`) → Enter → one undo restored the empty
      placeholder, redo brought `Hello` back; `Modern 복사본` → typed
      `Modern Undo` → one undo restored the old name in header and input;
      element id `format-badge` → typed `badge-two` → one undo showed
      `format-badge` in the layer list again, redo showed `badge-two`
    - **리소스 교체** (for Image/Button/Animator elements with a resource):
      paste a local image path (`svg/png/jpg/jpeg/webp/gif/bmp`) and press
      `파일로 교체`; the file is read, stored as a `data:` URL under
      `<old stem>.<new ext>` (keeping the resource's folder), the draft's
      `resources.<key>.src` is updated, the preview is rebuilt from the draft's
      own assets so the new image shows immediately, and the edit is one undo
      step. Invalid extension / missing / empty files show an error banner and
      leave the draft untouched. Saving writes the new asset into the user
      skin folder (`assets/card-bg.png` etc.)
    - **Canvas zoom & pan**: header `−` / `150%` / `+` buttons step through
      50/75/100/125/150/175/200% (clicking the percentage resets to 100%); the
      preview is drawn from a zoomed copy of the draft (rects, radii, gaps,
      slider metrics and text font sizes scaled) while inspector coordinates
      and drag/resize deltas stay in authoring pixels (pointer deltas are
      divided by the zoom, so dragging at 150% moves the element 2/3 as far).
      Drag with the **middle mouse button** on the canvas to pan it (the canvas
      sits on a larger pan surface with a live drag overlay, clamped to
      ±40..800 / ±40..600 px) and click the header `팬` button to reset the pan
      to 0,0
    - **Multi-select**: Ctrl- or Shift-click layer rows (or Ctrl-click
      additional layers) to select several elements. The layer header shows
      `N개 선택`, selected-but-not-primary rows are tinted, the inspector shows
      a `N개 요소 선택됨 · 복제/삭제/이동은 선택 전체에 적용` badge, and
      `복제`, `삭제` and the `X/Y/W/H` nudge buttons apply to every selected
      element (duplicate clones each element and selects the copies, with a
      `요소 N개 복제됨` toast). **Canvas group drag**: other selected elements
      get a thin secondary accent outline; dragging the primary outline moves
      every top-level selected element by the same delta (each clamped to its
      own parent bounds, 1 px steps, one undo step for the whole gesture), and
      clicking a secondary outline makes that element primary. Selected
      descendants of a selected container (and selected ancestors of the
      grabbed element) are skipped so nothing moves twice, and the
      duplicate/delete/nudge/group-drag targets are reduced to top-level
      selections the same way. Clicking a layer without a modifier returns to
      single selection; Ctrl-clicking the primary element while several are
      selected removes/advances the selection. Selection is pruned whenever an
      element is removed or undone. Verified: Modern `background` (clamped at
      0,0 because it fills the 768×281 skin) + `cover` multi-selected, drag
      +40/+25 → cover X/Y 25/37 → 65/62, one undo restored 25/37
    - **요소 색상** section in the selected element's inspector (shown for
      elements with color slots): `Image` 단색/재생 중/일시정지, `Text` 글자 색,
      `Slider`/`SeekBar`/`Knob` 트랙/채움/썸, `Spectrum` 저역/고역 색,
      `VuMeter` 저음/중음/고음/꺼짐/피크. Slot chips show a swatch and the
      current value; picking a slot pre-fills the input with its token, Enter
      or `색상 적용` accepts an existing theme token name or a literal CSS color
      (`#rgb`/`#rrggbb`/`#rrggbbaa`/`rgb()`/`rgba()`), and `기본값` clears the
      slot. Text color keeps literal CSS colors directly (the only slot the
      skin format allows literals in); for every other slot a literal color
      reuses an existing token with the same value or auto-creates a fresh
      `color-N` theme token holding that color and assigns the slot to it
      (`요소 색상: id.slot = color-1 (#22cc88, 새 테마 색상 자동 추가)`), so
      saved skins stay valid. Invalid input shows an error banner; every
      apply/reset is one undo step (undo removes an auto-created token again)
      and the preview updates immediately
    - **테마 색상** editor at the bottom of the inspector (also shown when no
      element is selected): compact token chips (color swatch + token name,
      scrollable list), the selected token shows a preview swatch, how many
      element slots reference it, and a free-form color input
      (`#rgb`/`#rrggbb`/`#rrggbbaa`/`rgb()`/`rgba()`, Enter or `색상 적용`).
      Invalid values show an error banner and leave the draft untouched; valid
      edits update the live skin preview immediately and are one undo step.
      `+ 색상` adds `color-N` (`#ffa42b`) and selects it; `색상 삭제` removes
      unused tokens only (tokens referenced by any Image/Text/Slider/Spectrum/
      VU meter color slot are refused with the usage count). A rename row
      under the selected token (input prefilled with the token name + `이름`
      button, Enter also applies) renames the token: kebab-case validation
      (1–64 chars), duplicate names rejected, the value and selection follow
      the new name and every element color reference (`Image` color tokens,
      `Text` color, `Slider`/`Spectrum`/`VuMeter` style colors) is rewritten
      with the updated count in the toast (`테마 색상 이름 변경: old → new
      (요소 참조 N곳)`); one undo step. Saved skin JSON and the undo/redo stack
      cover all token edits
    - **리소스** manager below the theme colors: paste a new image path
      (`svg/png/jpg/jpeg/webp/gif/bmp`) and press `추가` (or Enter) to add a
      resource — the key is slugged from the file stem (`My Logo.png` →
      `my-logo`, `-2`… on collisions, non-ASCII → `resource`), the `src` is
      `assets/<key>.<ext>`, the file is stored as a `data:` URL in the editor
      assets, the preview is rebuilt and the edit is one undo step. Token
      chips show each resource key with its usage count (`·N`); the selected
      resource shows key, `src`, usage text (`요소 N개에서 사용 중` /
      `사용 중인 요소 없음 (삭제 가능)`) and `리소스 삭제`, which removes
      unused resources only (references from Image, Button
      default/hover/pressed/disabled/alternate, Slider/SeekBar/Knob
      track/fill/thumb/cap and Animator are counted; used ones show an error
      banner with the count). A rename row (input prefilled with the selected
      resource key + `이름` button, Enter also applies) renames the key
      (`my-key`, kebab-case 1–64 chars, duplicates rejected), rewrites every
      element reference — Image, Button default/hover/pressed/disabled/
      alternate, Slider/SeekBar/Knob track/fill/thumb/cap and Animator — and
      keeps the existing `src`/asset (toast `리소스 이름 변경: old → new (요소
      참조 N곳)`); one undo step. The selected resource also shows an editable
      **`src` path input** (`경로` button or Enter applies; backslashes are
      normalized to `/`): paths must be relative image paths
      (`svg/png/jpg/jpeg/webp/gif/bmp`, no absolute/drive/`..` segments, not
      already used by another resource); the existing asset data is re-keyed
      to the new `src`, the preview is rebuilt and the change is one undo step.
      Invalid/empty/missing files show the same
      error handling as replace. Saving writes every resource asset (including
      newly added ones) into the user skin folder
    - **사용자 컨테이너 템플릿** (`AppCore::save_custom_template` /
      `delete_custom_template`, persisted in settings `customTemplates`):
      `템플릿 이름` input + `컨테이너를 템플릿으로 저장` (Enter also applies)
      stores the selected `Container` element as normalized JSON (only a
      Container is accepted; other selections show
      `컨테이너(Container) 요소만 템플릿으로 저장할 수 있습니다`). The list below
      shows saved templates; clicking a row inserts it into the selected
      container, its parent container or the root, centered in the parent and
      scaled down proportionally when the parent is smaller than the template,
      with fresh unique ids for the whole subtree, missing color/font token
      references remapped to the draft's first token (dropped when the draft
      has none) and one undo step (notice `템플릿 삽입: name → id`). The `×`
      button is a two-step delete (`확인` on the first click, notice
      `템플릿 삭제 확인: 'name' — 삭제 버튼을 한 번 더 클릭하세요`; second
      click deletes and shows `사용자 템플릿 삭제: name`). GUI verified: saving
      a Box showed the non-Container error for a selected Button, saved
      `card1` to `settings.json`, inserted it into the selected container as
      `container-1-copy-1` (rect `[0,0,200,90]` inside the 200×90 parent,
      notice + selected element), armed and confirmed deletion (`customTemplates`
      empty); unit test covers fresh ids, token remapping/dropping, parent
      clamping/scaling and root centering
    - **"복사본으로 저장"** validates the draft with `skin_core`, writes it to
      `<config dir>/skins/<id>/` via `AppCore::save_user_skin` (new id/name or
      the edited name/id, e.g. `my-test-skin` / `My Test Skin`), activates it
      with `AppCore::set_skin`, reloads the native renderer and returns to
      Player (persisted + verified across restart)

Measured on the development machine (debug build, 3-track fixture):

| State | Working set | Private |
| --- | --- | --- |
| Idle | ~70 MB | ~83 MB |
| Playing | ~79 MB | ~91 MB |

For comparison the Tauri build starts around 140 MB (WebView2 manager, GPU,
renderer, network, storage, crashpad) and grows past 400 MB after browsing
cover-heavy libraries.

## Not ported yet

- Text `letterSpacing` (GPUI 0.3 has no letter-spacing style; the built-in
  Modern/Odyssey skins do not use it). `Image.inset` 9-slice works for SVG
  and bitmap resources (PNG/JPEG/WebP/GIF/BMP/…, first frame for animated
  GIF/WebP)
- Layout: the six built-in DockLayout presets and `기본값으로 초기화` work in
  the Player view from `PlayerState.layout` (persisted), and the library
  sidebar width (310 px default, 220–560 px, splitter drag on either side,
  double-click reset to 310 px, persisted in `libraryWidth` + the layout tree)
  is ported; custom row-splitter editing (only the library splitter is
  draggable; Tauri locks the player/playlist split too) is not implemented,
  and Theme Gallery / Plugin Market render only the library sidebar + content
  split: they follow the layout's library side/width/hidden flags, but the
  player/playlist panes and their row/column arrangement from preset trees
  apply to the Player view only (Skin Maker is a full-window editor with no
  sidebar). Thumbnail scale resizes tiles/cards
  but does not change the sidebar width. Filtered
  native dialogs cover theme JSON, skin images and M3U files; folder pickers
  still use GPUI's generic platform dialog and validation still happens after
  picking (the dialog filter is a convenience, not a security boundary)
- Visualizer host extras: the analog VU meter (`kind: "vumeter"`) is rendered
  natively (needle rotation is CPU pre-rasterized in 0.5° buckets, at most
  every 50 ms, 512 px long-side cap, instead of a GPU transform); the JS
  visualizer host supports `setTimeout`/`setInterval`/`clearTimeout`/
  `clearInterval`/`queueMicrotask` and `performance.now()` (worker thread,
  bounded timers/callbacks, fail on timer throw), `self === globalThis`,
  `atob`/`btoa`, UTF-8 `TextEncoder`/`TextDecoder`, `structuredClone` and a
  bounded Worker message channel (`self.postMessage` outbox drained by the
  host; host→worker inbox dispatched to `onmessage`/`message` listeners), and
  `fetch` (`data:` URLs always; background HTTP(S) GETs with 2 MiB cap and 16
  pending limit only when `MOMSORY_GPUI_VISUALIZER_FETCH=1|true|yes|on`);
  the GPUI UI produces player-state messages (`type: "state"`, playing +
  current track) for `onmessage` handlers and consumes plugin→host
  `self.postMessage` `{type:"notice", text}` messages as the bottom notice
  (trimmed 1–200 chars, last per tick wins, invalid/other messages ignored),
  and there is still no storage or DOM/Canvas API (plugins draw by returning
  commands from `onFrame`). Timed-out workers are
  abandoned rather than killed: a pathological script that never yields to
  Boa's loop limit keeps its thread alive until the process exits (it no
  longer blocks the UI or the built-in bars). Re-checked 2026-12-30:
  `superui_boa_engine 0.3.3`'s `RuntimeLimits` exposes only
  `loop_iteration_limit`, `recursion_limit`, `backtrace_limit` and
  `stack_size_limit` and the crate has no interrupt/cancel hook, so killing a
  stuck worker would need an upstream Boa API or process isolation
- Updater extras: the real NSIS install → `/P /UPDATE` → uninstall E2E and
  the GUI-driven GPUI `설치 시작` flow were verified against the published
  v0.1.4 → v0.1.5 release assets, and the published v0.1.6 manifest/installer
  signature, signed-version binding and portable zip launch were verified
  (see above); resume requires servers to
  honour `Range`/`Content-Range`. Signed-version
  binding is implemented, but `MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION`
  defaults to off for older signatures. SMTC hardware-key handling is
  exercised by the OS only (see the SMTC section)
- GitHub Pages remote theme gallery: **published** at
  `https://zagk.github.io/momsory-themes/index.json` (repo
  `zagk/momsory-themes`: 6 themes `aurora-dusk`, `paper-day`, `rose-quartz`,
  `nord-frost`, `abel-editorial` — bundles Abel WOFF2 — and `pine-ledger`
  (added 2026-12-30, commit `48a0318`), which exercises the theme `style`
  schema — soft corners, row stripes, compact density, `textScale` 1.05,
  heading 1.1/caption 0.95 role scales, sidebar 1.05/playlist 0.95 widget
  scales, reduced motion and a gradient backdrop — plus UI/mono fallback stacks
  (`Segoe UI, Malgun Gothic` / `Cascadia Mono, Consolas`); index carries
  `revoked: []` and `updated: 2026-12-30`, with `preview` colors and SHA-256,
  plus a static gallery page); local tests use
  `MOMSORY_GPUI_THEME_INDEX`. The live Pages index, theme files and font were
  fetched and matched every `sha256`, and those exact bytes passed the app's
  `parse_index` / `validate_theme_file` checks. Live GUI E2E against the
  default URL: `원격 새로고침` showed `Momsory Themes · 6개 테마` with preview
  cards (incl. Pine Ledger `dark · pine · brass · compact`, `v1.0.0 ·
  themes/pine-ledger.json`); installing `Pine Ledger` wrote `themes/pine-ledger.json`
  (SHA-256 `b5f11e3f…` matching the index) and `theme-gallery/installed.json`
  `{ "pine-ledger": { "version": "1.0.0", "sha256": "b5f11e3f…" } }`, showed
  the `Try on 중: Pine Ledger` bar and notice `원격 테마 받음: Pine Ledger
  (pine-ledger) — Try on 중 · Keep it으로 유지`. Earlier E2E: `원격 새로고침`
  showed `Momsory Themes · 5개 테마`, and installing `Abel Editorial` wrote
  `themes/abel-editorial.json` + `themes/abel-editorial/fonts/Abel-Regular.woff2`,
  showed the `설치됨` badge and Try-on'd the cream theme with the Abel font
  (notice `… 번들 폰트 1개 등록 — Try on 중 · Keep it으로 유지`). The remote
  section has client-side search, mode chips, 정렬 (기본/이름/작성자) and
  "더 보기" paging (no server-side query or download counts; sorting is
  client-side only), only one index/theme request
  runs at a time, and cancellation is cooperative: `취소` sets a flag that the
  WinHTTP read loop checks between socket reads, so a single blocking call can
  still wait up to its timeout (2.5–6 s) before the request stops; a cancelled
  index fetch returns immediately without falling back to the offline cache
  (nothing is cached either) and a cancelled download installs nothing, and
  previews depend on the index's optional `preview`
  colors (the theme file itself is only parsed after download). Theme font
  stacks are resolved by GPUI (`resolve_font` + `add_fonts`); remaining stack
  entries are passed as `FontFallbacks` so missing glyphs cascade through the
  stack for installed system families (bundled fonts only work as the
  resolved primary; DirectWrite skips them in fallback mappings and falls back
  to its system fonts) and all mono labels + the root carry the fallback list;
  font bundles accept TTF/OTF/WOFF2/
  WOFF (WOFF2 decoded with `woff2-rs`, WOFF 1.0 rebuilt into SFNT, decoded
  output capped at 32 MiB; TTC/OTC collections are rejected; variable fonts
  register at their default instance only — re-checked 2026-12-30: `gpui 0.3.0`
  `Font` has only `family`/`features`/`fallbacks`/`weight`/`style`, no
  variation-axis field, so axis selection waits for an upstream GPUI API), are registered
  process-wide (fonts of a deleted theme stay registered until restart), and
  remote `preview` colors do not show fonts.
  Typography scale (`style.textScale`) mixing is implemented through the Mix &
  Match `sizes` (`크기`) part (which also blends or pins the `style.typeRoles`
  heading/body/caption and `style.widgetScales` sidebar/playlist/player/pages
  multipliers).
- Remote plugin market extras: **published** at
  `https://zagk.github.io/momsory-plugins/index.json` (repo
  `zagk/momsory-plugins`: `coral-rings` and `sunset-bars` visualizer ZIPs with
  SHA-256 and minisign signatures by the delegated publisher key `zagk`, plus
  the root-signed `delegations` record; local tests use
  `MOMSORY_GPUI_PLUGIN_INDEX`). The index was refreshed on 2026-12-30 (commit
  `8c64628`) to carry `revoked: []` (plugin-id revocation list) and
  `updated: 2026-12-30`; entries, ZIPs, `.sig` files and signatures are
  unchanged, and the repo README now documents the `tool` kind and revocation
  fields. The live Pages index, ZIPs and `.sig` files
  matched the index SHA-256/signature fields, and those exact bytes passed
  strict `verify_plugin_package_with_delegations` (root delegation + delegated
  publisher key, version-bound `1.0.0`, `require_signature` and
  `require_signed_version` on) and in-memory ZIP extraction. Live GUI E2E
  against the default URL: `원격 새로고침` listed 2 plugins (`서명 있음`,
  `게시자 zagk` chips); installing `Coral Rings` reported `minisign 서명
  검증됨 (게시자 zagk 위임 키)`, wrote `plugins/coral-rings/{plugin.json,visualizer.js}`,
  and activating it from the local catalog rendered the coral rings in the
  Modern skin Spectrum slot. Minisign
  signatures are verified when an
  entry lists `signature` (or when the strict env flags are set); key
  rotation (several trusted keys in `MOMSORY_GPUI_PLUGIN_PUBKEY`) and
  revocation (environment `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` plus the index's
  `revokedKeys`) are implemented, along with **per-publisher key delegation**
  (index `delegations` signed by a root-trusted key over
  `momsory-plugin-publisher-v1:<publisher>:<base64 .pub>`; entries name
  `publisher`; keys of one publisher never verify another publisher's package;
  every delegation for the entry's publisher must verify fail-closed),
  but delegation is one level only (no transitive delegation and no
  separate/web-of-trust publisher registry — the index itself is the
  transport and delegations are checked against the app's root keys),
  revocation only applies to the last fetched/cached index (no
  separate signed revocation feed is fetched before the index is loaded),
  unsigned packages are still accepted by default, and signing tooling
  (producing `.sig` files from the maintainer key) is external to the app:
  `scripts/sign-plugin.ps1 -ZipPath <zip> -Version <ver> [-KeyPath <key>]
  [-Password <pw>]` wraps the Tauri CLI `signer sign --app-version` output
  (one base64 line, trusted comment carries `version:<ver>`) and prints the
  SHA-256 + index signature. Verified with a throwaway key that
  `verify_plugin_signature` accepts the produced `.sig` and
  `verify_plugin_signed_version` accepts the matching version and rejects a
  different one. Creating *new* signed packages still needs the encrypted
  offline publisher key passphrase (`keys/momsory-publisher.key`).
  Search, kind chips, 정렬 (기본/이름/작성자) and "더 보기" paging are
  client-side only (no server-side query or download counts; sorting is
  client-side only), one install runs at a time (both the index
  refresh and the package download have a cooperative `취소` button; a single
  blocking WinHTTP call can wait up to its 2.5–6 s timeout), and installed
  plugins are not auto-enabled. DSP (`wasm` via wasmtime), action, visualizer
  and VU-meter (`vumeter`, shared AIMP analog skins) plugins install and work
  through the existing core/host; enabling any `vumeter` plugin shows the
  native analog VU meter and right-click picks the AIMP skin

## Marketplace design (Glint-style)

### Theme Studio vs Skin Maker (scope boundary)

momsory has two visual editors inherited from two lineages (the Tauri app's
declarative player skins and Glint's whole-window themes). They are kept as
separate layers so they do not compete for the same appearance settings:

| Layer | Owned by | Edits | Published through |
| --- | --- | --- | --- |
| **App theme** | Theme Gallery core + **Theme Studio** plugin (Glint-style `tool` plugin with the `looks` capability) | Whole-window chrome: palette slots (`bg`, `panel`, `panelAlt`, `border`, `text`, `muted`, `dim`, `accent`, `accentAlt`, `control`, `onControl`, `coverBg`, `glow`), UI/mono font tokens & stacks, and theme-level style options (`style.corners`, `style.stripes`, `style.density`, `style.textScale`, `style.typeRoles`, `style.widgetScales`, `style.motion`, `style.backdrop`; future window/background style) in portable theme JSON | `momsory-themes` gallery / local `<themes>/*.json` |
| **Player skin** | **Skin Maker** (built-in full-window editor) | Player-stage composition only: declarative `skin.json` elements (cover, title, sliders, buttons, spectrum/VU slots, containers), rects/anchors, resources, custom container templates, and the skin's own player-local theme tokens | user `<config>/skins/<id>/skin.json` |

Rules that keep the boundary stable:

1. **App chrome has one source of truth: the active app theme** (including
   Mix Try-on and a `looks`-gated `theme-preview` from a plugin page). Tauri's
   `skin.chrome` / `skin.chromePalette` fields are intentionally **not**
   ported to GPUI; a player skin never restyles the sidebar, playlist,
   dialogs, menus or window chrome. GPUI's player stage is drawn by the active
   skin; everything around it uses the app theme palette.
2. **Skin Maker edits only `skin.json`.** Its skin-local `theme.colors` /
   `theme.fonts` tokens color elements inside the player stage. It does not
   edit theme JSON, the Theme Gallery catalogue, or app-chrome colors, and it
   does not gain `looks`-like permissions.
3. **Theme Studio edits only theme JSON through `looks`.** The `tool` page
   protocol gives it no skin or arbitrary file APIs: it receives the active
   theme as `init.theme` and returns validated `theme-preview` /
   `theme-save` messages (kebab theme id, `palette::validate_theme_file`,
   canonical `theme_to_json`). A `storage`-gated `storage-set` only persists
   the plugin's own JSON settings under `<config>/plugin-storage/` (≤ 64 KiB);
   it never reads or writes `skin.json`.
4. **Placement and naming.** Theme Studio is reached as a Theme Gallery /
   plugin page ("앱 테마 스튜디오" concept), not as a replacement for the
   sidebar's `Skin Maker` ("플레이어 스킨 편집기" concept). Shared patterns
   (live preview, Try-on, validate-then-save, fonts resolution) stay in core;
   the plugins only produce data.
5. **Where a new requested setting belongs.** If it changes composition
   inside the player panel (widget positions, artwork, which bound element is
   shown), it goes to Skin Maker / `skin.json`. If it changes the surrounding
   UI or the whole window's look (chrome palette, chrome fonts, layout of
   app-level panels, backdrop/motion), it is an app-theme option, authored by
   Theme Studio / theme JSON. **One-way bridge (implemented):** Theme Studio
   can start a theme from the active player skin's palette: the host passes a
   read-only `init.skin` snapshot (`{id, name, colors, chromePalette}` — colors
   only, no elements/resources/fonts) and the `활성 스킨 색상 가져오기` button
   maps it onto the 14 theme colors + mode as one undoable edit; Skin Maker
   never edits or overrides the app theme, and tool pages have no skin write
   APIs.
6. **Current status.** GPUI enforces rules 1–3 (app chrome and `palette()`
   follow the app theme / `plugin_theme_preview`; `tool` pages have no skin
   APIs), `skin.chrome` is not read by the GPUI renderer, and the built-in
   **Theme Studio** plugin edits only theme JSON through `looks` plus its own
   `storage` draft (never `skin.json`). Future theme-schema extensions should
   be placed on the app-theme side only unless they are player-internal.

### Themes

Themes are small, code-free JSON files (no scripts). They change the whole
window: app chrome, player card, fonts, typography scale, corners, row
stripes, backgrounds and optional
motion. A theme only needs `bg`, `panel`, `text` and `accent`; missing colors
are derived by mixing (like Glint's theme files). Optional **font tokens**
are a `fonts` object: `{ "fonts": { "ui": "Georgia", "mono": "Consolas" } }`
or a **fallback stack** `{ "fonts": { "ui": ["Inter", "Segoe UI",
"Malgun Gothic"], "mono": ["JetBrains Mono", "Consolas"] } }` (both keys
optional; omitted `ui` uses the app default `Segoe UI`, omitted `mono` uses
`Cascadia Mono`). Each entry is 1–48 characters of letters, digits, spaces,
`-`, `_`, `.` and cannot start/end with `.` or `-`; a stack lists 1–4 entries
(trimmed, duplicates dropped, anything else rejected with a `fonts.ui` /
`fonts.mono` error). `palette::resolve_palette_fonts` picks the first family
of each stack that GPUI's text system can resolve (an installed font or a
bundled theme font), so a theme written for a font the user does not have
falls through to the next entry (or to the default); the requested stack is
kept for export. The remaining stack entries are also applied as GPUI
`FontFallbacks` (DirectWrite per-glyph fallbacks for installed system
families) on the root UI font and on every mono label (`palette_ui_font` /
`palette_mono_font`), so e.g. a Korean caption in a Latin-first stack uses
the second family (Batang / Malgun Gothic / …) instead of the generic system
fallback.

**Font bundles** let a theme ship its own fonts: put `*.ttf` / `*.otf` /
`*.woff2` / `*.woff` files in `<config dir>/themes/<id>/fonts/` (works for
`<id>.json` and for `<id>/theme.json` bundle folders; ≤ 8 files, ≤ 8 MiB per
file, ≤ 16 MiB total; hidden entries, sub-folders, symlinks and other
extensions are ignored, empty files skipped). WOFF2 and WOFF files are kept
as-is in `fonts/` and converted to SFNT bytes when registered (decoded size
≤ 32 MiB; corrupt wrappers are skipped with a warning and retried on the next
theme reload). They are registered with GPUI's text system at startup and on
every theme reload. The remote theme index can ship the same bundle with an
optional `fonts` array per entry:
`{ "file": "themes/aurora/Inter-Regular.ttf", "sha256": "…" }` (`file`
resolved like the theme `file`, SHA-256 optional, `.ttf`/`.otf`/`.woff2`/
`.woff` only, ≤ 8 entries; hashes apply to the downloaded compressed file) —
all fonts are downloaded and verified before anything is written,
installed to `<themes>/<id>/fonts/` (stale fonts of a previous bundle are
removed; reinstalling a theme without `fonts` drops the bundle folder), and a
failed font download or hash mismatch leaves the installed theme untouched.
A hand-made bundle theme folder `<themes>/<id>/theme.json` owns its id:
installing a remote theme with that id is refused with `같은 id의 번들 테마
폴더가 이미 있습니다: <id> (…path…) — 설치하려면 먼저 폴더를 옮기거나
삭제하세요` before anything is written, so the folder (and its fonts) is
neither deleted as a stale font bundle nor shadowed by `<id>.json` (covered by
`remote_theme_font_bundles_validate_download_install_and_clean_up` with and
without bundled fonts).
`theme_to_json` (JSON button / 파일 저장 / Mix Keep it) writes `fonts` only
for keys that were specified (a single family as a string, a stack as an
array), and the theme parser accepts the round-tripped JSON.

**Theme style** is an optional `style` object in the same theme file:

```json
"style": { "corners": "square", "stripes": true, "density": "compact", "margin": 12, "textScale": 1.1, "typeRoles": { "heading": 1.15, "caption": 0.9 }, "widgetScales": { "sidebar": 1.15, "playlist": 1.1, "player": 1.05, "pages": 0.95 }, "motion": "reduced", "backdrop": "gradient" }
```

- `style.corners` (default `"default"`): `default` = 1.0× base corner radii,
  `square` = 0 (all `rounded(...)` app-chrome radii become 0), `soft` = 0.55×,
  `round` = 1.45×. Every app-chrome `.rounded(...)` in `crates/momsory-gpui/
  src/ui.rs` goes through `Palette::corner_radius(base)`, so buttons, cards,
  inputs, badges, popovers, the player card and theme/mix preview cards follow
  the theme together; only the drag-preview chip keeps a fixed radius.
- `style.stripes` (default `false`): alternating list-row bands — even library
  track rows and odd playlist rows (list, card and thumbnail views) get
  `panelAlt` at 0.35 opacity when they are neither active nor custom-colored;
  hover and active/custom backgrounds still win.
- `style.density` (default `"default"`): `"compact"` = 0.85× spacing multiplier
  via `Palette::space(base)`, applied to 519 padding/gap/margin call sites in
  `ui.rs` (`.p`/`.px`/`.py`/`.pt`/`.pb`/`.pl`/`.pr`/`.mx`/`.mt`/`.mb`/`.mr`/
  `.gap`, with `tp.space` in theme/mix preview cards). Fixed widths/heights,
  font sizes, corner radii and the 3 drag-preview chip spacings stay unchanged,
  so compact mode tightens sidebar/nav/list rows, card and panel padding,
  gutters and stack gaps without shrinking text or scaling fixed-height
  controls; it is safe where spacious spacing would overflow. Only `default`
  and `compact` are accepted (`style.density must be default or compact (got
  '…')`); export writes `"density":"compact"` (alongside `corners`) when
  compact, and Mix keeps the Base theme's density.
- `style.margin` (default `14`, range `0–32` px): margin of the **playing bar
  (player panel) and playlist** in the Player view (`Palette::margin`, exposed
  in Theme Studio's 스타일 tab as `바깥 여백 (margin · 0 = 그리드)`). It is used
  for the player panel (left/right/top), playlist panel (left/right/bottom) and
  the player↔playlist column gap only; Theme Gallery, Plugin Market and plugin
  pages (Theme Studio) keep their fixed `p.space(18)` outer padding so all three
  pages display identically regardless of the theme margin. **`0` is grid
  mode**: the player/playlist margins and gap become 0 and
  `Palette::corner_radius` returns 0, so the playing bar and playlist sit flush
  against the sidebar and window edges with square corners. Values outside
  0–32 and non-numbers are rejected (`style.margin must be a number from 0 to
  32 (got …)`; JSON `null` behaves like an omitted field); export writes
  `"margin"` (rounded to two decimals) only when it differs from 14 (alongside
  `corners`), and the Mix & Match `sizes` part blends it numerically with the
  ratio or pins it to Base/Accent like the other size multipliers. Theme
  Studio's clean JSON copy omits `margin` at the default 14 and keeps
  `margin: 0`.
- `style.textScale` (default `1.0`, range `0.85–1.2`): typography multiplier
  applied by `Palette::font_size(base)` to all 316 `.text_size(px(...))` call
  sites in `ui.rs` (including the dynamic library/playlist/appearance sizes),
  so sidebar labels, page headings, buttons, dialog text, plugin pages and
  theme/mix preview cards all scale together; only the fixed drag-preview chip
  stays at 11 px. Values outside 0.85–1.2 and non-numbers are rejected
  (`style.textScale must be a number from 0.85 to 1.2 (got …)`); export rounds
  to two decimals and writes `textScale` only when it differs from 1.0 (along
  with `corners`), and the Mix & Match `sizes` (`크기`) part blends the scale
  numerically with the ratio or pins it to Base/Accent (see Mix parts). At the
  1.2× maximum some single-line captions truncate with their normal ellipsis
  and the scrollable library list shows fewer rows, by design.
- `style.typeRoles` (optional object; `heading` / `body` / `caption`, each
  0.8–1.3, default 1.0): per-role typography multipliers composed with
  `textScale` in `Palette::font_size(base) = base × textScale × role`. Roles
  are assigned deterministically by the base size band of each call site:
  `base >= 13.5` is a heading (e.g. 29 px gallery title, 22 px player title,
  18–15 px page/section headings), `base <= 10.5` is a caption (8–10.5 px
  chips, meta, helper labels) and 11–13 px is body text; dynamic user
  appearance sizes (library/playlist track, title and sub sizes) use the same
  band rule at runtime. This covers all 316 `.text_size(px(p.font_size(...)))`
  call sites (plus `tp.font_size` in theme/mix preview cards) without touching
  individual widgets. Unknown role keys, non-numbers and values outside
  0.8–1.3 are rejected
  (`style.typeRoles.<role> must be a number from 0.8 to 1.3 (got …)`); export
  writes only non-default roles (rounded to two decimals) inside `typeRoles`
  and emits the `style` object whenever any role is non-default; the Mix &
  Match `sizes` (`크기`) part blends these multipliers numerically with the
  ratio or pins them to Base/Accent, alongside the global `textScale`.
- `style.widgetScales` (optional object; `sidebar` / `playlist` / `player` /
  `pages`, each 0.8–1.3, default 1.0): per-widget typography multipliers
  composed last in `Palette::widget_font_size(widget, base) = base ×
  textScale × role × widgetScale` (clamped 1–400 px); `Palette::font_size`
  remains the chrome-only path. Widget areas: `sidebar` — the library sidebar
  header, search box, nav items (`nav_item`, `plugin_page_nav_items`), folder
  rows, track rows and list/grid/thumbnail views (8 functions, 30 call sites);
  `playlist` — queue panel header/search/sort controls, folder cards,
  list/thumbnail rows and compact rows (7 functions, 23 call sites); `player`
  — `player_card`, `eq_panel`/`eq_preset_chip`, `analog_vu_element` and
  `skin_element` player-stage elements (5 functions, 18 call sites); `pages` —
  Theme Gallery (`render_themes`, theme cards, remote gallery, Theme Mix
  panel), Plugin Market (cards + remote market), plugin pages
  (`render_plugin_page`, `plugin_page_*` nodes and sections), Skin Maker
  (`render_editor`, `editor_*` panels) and the Options overlay
  (`render_options`, `options_*`) (34 functions, 205 call sites). The remaining
  41 `p.font_size(...)` call sites are window chrome — title bar, toast
  notice, drag/scan overlays, confirm dialog and popover menus (layout/queue/
  track/VU/smart/queue-sort) — and follow `textScale` × `typeRoles` only, so a
  larger sidebar never inflates a menu. Unknown keys, non-numbers and values
  outside 0.8–1.3 are rejected (`style.widgetScales.<name> must be a number
  from 0.8 to 1.3 (got …)`); export writes only non-default widget keys
  (rounded to two decimals) inside `widgetScales` and emits `style` whenever
  any scale is non-default. The Mix & Match `sizes` part blends all four
  multipliers numerically with the ratio and Base/Accent pins take that
  theme's scales verbatim; corners, stripes, density, motion and backdrop
  still follow Base. GUI-verified (2-track fixture, `actionPluginsEnabled:
  ["theme-studio"]`, built-in `Theme Studio`): expanding `스타일` showed the
  four sliders `사이드바 글자 배율 (sidebar)`, `재생목록 글자 배율 (playlist)`,
  `플레이어 글자 배율 (player)` and `페이지 글자 배율 (pages)` at `1 ×`
  between two new dividers; stepping sidebar ▶ ×3 to `1.15 ×` enlarged the
  sidebar header/search/library rows/skin card/nav labels while the plugin
  page text stayed unchanged; playlist ▶ ×2 (`1.1 ×`), player ▶ ×1 (`1.05 ×`)
  and pages ▶ ×1 (`1.05 ×`, visibly enlarging the whole Theme Studio page)
  persisted `draft {widgetSidebar:1.15, widgetPlaylist:1.1, widgetPlayer:1.05,
  widgetPages:1.05}`, summary `미리보기 7회 · 색상 14개 · 모서리 default ·
  위젯 사이드바 1.15× · 재생목록 1.1× · 플레이어 1.05× · 페이지 1.05×`;
  `테마 저장` wrote `themes/midnight-studio-custom.json` with
  `"style":{"corners":"default","widgetScales":{"sidebar":1.15,"playlist":
  1.1,"player":1.05,"pages":1.05}}` and `activeTheme:
  "midnight-studio-custom"`; the Player view then showed the larger sidebar,
  player card and playlist while the title bar and toast stayed at base size;
  after an app restart the custom theme stayed active with the same scaled
  sidebar/player/playlist.
- `style.motion` (default `"full"`): `"full"` enables two one-shot GPUI
  animations — the main view content fades in over 220 ms (ease-out opacity,
  keyed by `view_serial`, which increments at every Player / Editor / Plugins /
  PluginPage switch) and the bottom notice toast fades in while sliding up
  8 px over 200 ms (`notice_animation_id` = FNV-1a hash of the notice text, so
  re-renders and ticks never restart it). `"reduced"` renders both immediately
  at full opacity without animation wrappers; view switches, notices and all
  layout remain identical. Unknown names and non-strings are rejected
  (`style.motion must be full or reduced (got '…')`); export writes
  `"motion":"reduced"` only when reduced, and `mix_palettes` keeps the Base
  theme's motion.
- `style.backdrop` (default `"solid"`): `"gradient"` paints the window root
  with GPUI's 135° `linear_gradient` from `bg` to `backdrop_end`, where
  `backdrop_end = mix(bg, accent, 0.20)` (20% accent tint of `bg`; stored in
  `Palette::backdrop_end`). `theme_backdrop(&Palette)` is used by the root
  container and by `theme_preview`, so the gradient shows in the main-area
  background and panel gutters on every page (Theme Gallery, Player, plugin
  pages, Theme Studio's own gutter) and in theme/mix preview cards; the
  sidebar stays solid `panel`. Text colors are unchanged (the tint is only 20%
  of `bg`), so contrast is not reduced. Unknown names and non-strings are
  rejected (`style.backdrop must be solid or gradient (got '…')`); export
  writes `"backdrop":"gradient"` only when gradient (alongside `corners`), and
  `mix_palettes` keeps the Base theme's backdrop and end color.
- Invalid corner names, non-boolean `stripes`, unknown `density` names,
  out-of-range `margin` / `textScale` / `typeRoles` / `widgetScales` values (or
  unknown role/widget keys), unknown `motion` / `backdrop` names and unknown
  fields inside `style` are rejected by the parser; `style` is omitted from the
  canonical export when all its options are default, and `mix_palettes_custom`
  keeps the Base theme's corners, stripes, density, motion and backdrop
  (typography scale, per-role multipliers and per-widget multipliers follow
  the `sizes` Mix part).
- Theme Studio's `모서리` choice, `목록 줄무늬 (stripes)` toggle, `배치 밀도
  (density)` choice, `배경 스타일 (backdrop)` choice, `모션 (motion)` choice,
  `글자 배율 (textScale)` slider, role sliders (`제목 배율 (heading)` /
  `본문 배율 (body)` / `설명 배율 (caption)`) and widget sliders (`사이드바
  글자 배율 (sidebar)` / `재생목록 글자 배율 (playlist)` / `플레이어 글자
  배율 (player)` / `페이지 글자 배율 (pages)`) edit this object with live
  preview, and the Theme
  Gallery's preview cards, player previews and remote theme cards use the
  parsed palette (their own card radius, spacing, text and backdrop follow the
  selected/current theme palette).

**Light-theme appearance defaults.** `AppearanceSettings` ships dark-panel
defaults for list text (`DEFAULT_TITLE_COLOR` `#e3eaf2` and `DEFAULT_TRACK_COLOR`
`#c6d2e0`), which are unreadable on a light sidebar. `ui.rs` routes every list
title/track ink through `appearance_title_color(&p, configured)` /
`appearance_track_color(&p, configured)`: custom colors are kept verbatim, but
when the configured value equals the respective dark default (trimmed,
case-insensitive) and `relative_luminance(p.panel) >= 0.45`, the palette's
`text` color is used instead. Built-in light themes (e.g. `odyssey-paper`) and
the light `Catppuccin Latte` preset therefore keep library/playlist rows
readable without touching Appearance; verified in GUI after a restart on the
saved `latte-studio` theme and unit-tested with `midnight-studio` (dark, keeps
the configured defaults) vs `odyssey-paper` (light, swaps only the untouched
defaults to palette text, custom colors and invalid values handled as
described).

Built-ins live in `crates/momsory-gpui/themes/*.json`; user themes go in
`<config dir>/themes/<id>.json` (the file name is the theme id). The full
built-in example (`themes/midnight-studio.json`):

```json
{
  "momsory": "theme",
  "version": 1,
  "name": "Midnight Studio",
  "author": "momsory",
  "about": "차분한 네이비 패널과 앰버 하이라이트.",
  "tags": ["dark", "modern", "amber"],
  "mode": "dark",
  "colors": {
    "bg": "#0c1117",
    "panel": "#121820",
    "panelAlt": "#17202a",
    "border": "#222d3a",
    "borderSoft": "#1a222c",
    "text": "#e9eef5",
    "muted": "#8795a7",
    "dim": "#5c6a7b",
    "accent": "#ffa42b",
    "accentAlt": "#ff6a00",
    "control": "#17202a",
    "onControl": "#e9eef5",
    "coverBg": "#16202b",
    "glow": "#ff7a18"
  }
}
```

Minimal user theme (`<config dir>/themes/sunrise-clay.json` — works as-is):

```json
{
  "momsory": "theme",
  "version": 1,
  "name": "Sunrise Clay",
  "mode": "dark",
  "colors": {
    "bg": "#1b1410",
    "panel": "#2a1f18",
    "text": "#fff1e0",
    "accent": "#ff8a3d"
  }
}
```

- **Try on / Take it off** — preview live without saving; taking it off
  restores the last kept theme. Nothing is written until **Keep it**.
- **Keep it** — saves `activeTheme` to `<config dir>/gpui-state.json`; the
  kept theme is applied on the next launch.
- **Mix parts** — *done for color groups, fonts, typography scale and single
  slots*: Base × Accent blend at 10–90% with contrast repair (Mix & Match
  panel), per-part sources (배경·표면 / 텍스트 / 포인트 / 폰트 / 크기) and
  per-slot color overrides applied last (14 keys, hex input), saved as a user
  theme JSON. `크기` (`sizes`) blends the theme-wide `style.textScale`, the
  per-role multipliers (`style.typeRoles` heading/body/caption) and the
  per-widget multipliers (`style.widgetScales` sidebar/playlist/player/pages)
  numerically with the ratio or pins them to Base/Accent.
- **Import / Export** — *done as clipboard JSON*: `JSON` copies a card's
  portable theme JSON, `JSON 가져오기` validates pasted JSON (Momsory theme,
  VS Code color theme or Windows Terminal scheme — external ones are converted
  to Momsory theme JSON), dedupes the file id and Try-ons the result.
- **Remote gallery (published, `src/remote_themes.rs`)** — *live at the
  default GitHub Pages URL*: the Theme Gallery starts with a
  `원격 테마 갤러리` section above the local cards. The index URL comes from
  `MOMSORY_GPUI_THEME_INDEX` (full URL of `index.json`, e.g.
  `http://127.0.0.1:8765/index.json`, for local fixtures) or the published
  `https://zagk.github.io/momsory-themes/index.json`. `원격 새로고침` fetches
  the index with WinHTTP (HTTP/HTTPS, system TLS/proxy, 256 KiB cap) on GPUI's
  background executor — the UI stays responsive and shows a spinner /
  `불러오는 중…` status instead of blocking — validates it (version 1,
  kebab-case ids, no built-in id collisions, no duplicates, 64-hex `sha256`),
  shows `name · N개 테마` and caches it at `<config>/theme-gallery/index.json`
  keyed by URL; on the next launch the cached index is shown immediately (with
  a `캐시` badge) and a failed refresh (offline/server error/bad JSON) falls
  back to the cache with `오프라인 캐시 사용 · N개 테마 (...)`. Each remote
  card shows name, id, author, about, tags, version/file and a `받기` button
  (`다시 받기` once installed). If the index entry carries an optional
  `preview` color summary (`bg` + `accent` hex required; `panel`,
  `accentAlt` are derived when omitted, and `text` falls back by background
  luminance via `preview_text_fallback` — `#e9eef5` for dark backgrounds,
  `#18202b` for light ones, with `#rgb` shorthand expanded first — covered in
  `parse_index_normalizes_entries_and_rejects_invalid_ones`) the card draws a compact mock window
  (sidebar/card/bottom bar) with those colors **before** downloading; entries
  without a valid preview show text only. Clicking `받기` downloads on the
  background executor (the button shows a spinner / `받는 중…`; one install
  runs at a time): the `file` path is resolved relative to the index URL (or
  used as-is for absolute `http(s)://`; `..`, absolute paths and other schemes
  are rejected), downloaded with a 64 KiB cap, SHA-256 verified when the index
  lists `sha256` (mismatch shows `테마 파일 해시가 인덱스와 다릅니다…` and
  installs nothing), validated as a Momsory theme without writing, then
  written atomically to `<config>/themes/<id>.json`. The local theme list is
  reloaded and the downloaded theme is **Try on** immediately (Keep it / Take
  it off / delete then work like any user theme). Index schema:
  `{"version":1,"name","updated","themes":[{"id","name","author","about"
  (or `description`),"tags","mode","version","file","sha256","preview":
  {"bg","panel","text","accent","accentAlt"}}],"revoked":["theme-id"]}`
  (`preview` and `revoked` optional). **Update / revocation flow**: successful
  installs are recorded in `<config>/theme-gallery/installed.json`
  (`{ "<id>": { "version", "sha256" } }`, merged per id; missing or corrupt
  files read as `{}` — metadata is advisory). Each remote card compares the
  index entry with that record using numeric-aware version comparison, and a
  changed hash at the same version also counts as an update: instead of
  `설치됨` / `다시 받기` it then shows an `업데이트 가능` badge and an
  `업데이트` primary button, and reinstalling updates the record. Deleting a
  user theme (`delete_theme`) forgets its record via `forget_installed` (a
  missing record leaves the file untouched), so `installed.json` does not keep
  stale ids. Saving a theme from a plugin page (`theme-save`, e.g. Theme
  Studio overwriting `<id>.json`) also forgets that id's record so the remote
  card offers the original remote copy again instead of reporting the locally
  saved theme as the installed package. Importing a theme (`import_theme_text`)
  forgets a leftover record for its id the same way, and every gallery refresh
  prunes records whose user theme file (`<id>.json` or `<id>/theme.json`) no
  longer exists via `prune_installed` (file rewritten only when something was
  dropped; covered in `installed_meta_roundtrip_and_update_state` and
  `installed_plugin_meta_roundtrip_and_update_state` with keep/no-op/prune-all
  cases). `revoked`
  (≤ 256 kebab ids, deduplicated, no built-in ids) hides those entries from
  the remote cards and the active count; if a revoked theme is still installed
  locally, the section keeps the local copy but shows `⚠ 철회된 테마: <id> —
  로컬 사본이 남아 있습니다. 테마 카드에서 삭제하는 것을 권장합니다.`.
  **Overwrite guard**: when `<themes>/<id>.json` or a non-bundle
  `<themes>/<id>/` folder (no `theme.json`; e.g. a hand-made font folder that a
  font-less install would delete) already exists locally and the gallery has
  no install record for `id` (a user-authored/imported theme that happens to
  use the remote id), the first `받기` click does not download — it arms
  `덮어쓰기 확인` with notice `같은 id의 로컬 테마 파일 또는 폴더가 이미 있습니다:
  <id> — 덮어쓰려면 '덮어쓰기 확인'을 한 번 더 누르세요`, and only the second
  click downloads and overwrites. The gate reads the on-disk install record
  (`unmanaged_theme_conflict`) and `download_theme_cancellable` enforces the
  same `OverwritePolicy::Refuse` check before the download **and** again right
  before writing, so a local copy created while the download is in flight is
  not replaced (only the confirmed click passes `OverwritePolicy::Allow`).
  Gallery-managed themes keep the explicit `다시 받기`/`업데이트` flow without
  the extra confirm, bundle-folder ids are still refused by the downloader, and
  leaving the view (`set_view`), starting another install or completing a
  refresh clears the armed button. Conflicting cards carry a `로컬 파일 있음`
  badge before any click (`RemoteGalleryState::overwrite_conflicts`, computed
  from the on-disk install record via `remote_theme_conflicts` and refreshed on
  startup, refresh and local theme reloads; never read per frame in render).
  Unit tests
  `remote_overwrite_gate_arms_once_and_clears_on_proceed_or_switch`,
  `remote_conflict_sets_cover_only_unmanaged_local_copies`,
  `unmanaged_local_themes_and_plugins_are_detected` and
  `remote_download_refuses_unmanaged_local_overwrite_until_allowed` cover the
  gate, cached badge sets, conflict detection and the write-path check.
  GUI-verified end-to-end with a local Node HTTP server at
  `http://127.0.0.1:8765/index.json`: v1.0.0 index → `원격 새로고침` showed
  `Flow Fixture Gallery · 1개 테마` and the `Aurora Dusk` card (#39d353
  preview) → `받기` wrote `themes/aurora-dusk.json` v1 and
  `installed.json` `{ "aurora-dusk": { "version": "1.0.0", "sha256":
  "a7214cce…" } }`, showed the `설치됨` badge, `다시 받기` button and the
  `Try on 중: Aurora Dusk` strip; switching the server to v2.0.0 (#58a6ff,
  new sha256) and refreshing showed the `업데이트 가능` badge, `v2.0.0`,
  blue preview and `업데이트` button → clicking it wrote the v2 theme
  (#58a6ff) and `installed.json` version `2.0.0`, sha `4db2181d…`, badge back
  to `설치됨`; serving `"revoked": ["aurora-dusk"]` and refreshing hid the
  remote card (0개), kept the local theme file and metadata untouched, and
  showed `⚠ 철회된 테마: aurora-dusk — 로컬 사본이 남아 있습니다. 테마
  카드에서 삭제하는 것을 권장합니다.`. Unit tests cover `revoked`
  normalization/dedupe/limits/invalid ids, installed metadata round-trip,
  forget semantics (entry removed; missing id leaves the file bytes unchanged;
  a forgotten id evaluates to `NotInstalled` while the other recorded id keeps
  `Installed`) and corrupt-file fallback, and update-state comparison (newer index version,
  newer local version, same version+hash, same version+changed hash, missing
  hash).
  Verified end-to-end against a local Node HTTP server with artificial
  latency (loading/installing states, preview cards, install, hash failure,
  restart with cached offline index). **Search / filter / paging** was
  verified with local fixtures of 14 themes (`remote-01`…`remote-14`, modes
  cycling dark/light/system, odd names `Aurora Dusk NN`, even `Paper Day NN`)
  and 12 plugins (`plug-01`…`plug-12`, kinds cycling DSP/VIS/ACTION): the
  theme gallery first showed `14개 중 9개 표시`, `aurora` narrowed it to
  `7 / 7개 표시 · 전체 14개`, adding the `light` chip left 2 cards
  (`remote-05`, `remote-11`), clearing the query with `light` active showed
  `5 / 5개 표시 · 전체 14개`; `전체` + `더 보기 (5개 남음)` revealed
  `remote-10`…`remote-14` and the count became `14개` with the button gone.
  The plugin market showed `12개 중 9개 표시` + `더 보기 (3개 남음)`, `pulse`
  matched 4 cards (`4 / 4개 표시 · 전체 12개`), adding `VIS` produced
  `0 / 0개 표시 · 전체 12개` with the empty-filter message, `DSP` showed the
  4 pulse cards, clearing the query kept the 4 DSP cards, `전체` + `더 보기`
  showed `plug-10`…`plug-12` with the button gone; unit tests cover the query
  term matching, theme mode / plugin kind chips, field coverage
  (id/name/author/tags/about/permissions) and sort orders (기본/이름/작성자,
  case-insensitive tie-breaks, composed with filters). **Sort** was verified
  with a 3-theme / 3-plugin index as described in the feature section above.
  **Cancel (`취소`)**: `fetch_index_cancellable`, `download_theme_cancellable`,
  `fetch_plugin_package_cancellable` and `http_get_cancellable` take an
  `AtomicBool` checked before sending, after the response headers and before
  every body read; cancellation returns `CANCELLED_ERROR`
  (`요청이 취소되었습니다`). The `취소` buttons (`remote-themes-cancel`,
  `remote-plugins-cancel`, and per-card `remote-theme-cancel-{i}` /
  `remote-plugin-cancel-{i}` next to the `불러오는 중…` / `받는 중…`
  buttons) set the flag: a cancelled refresh shows the neutral status/notice
  `… 새로고침 취소됨` with no red error and without using or writing the
  cache, a cancelled download shows `… 받기 취소됨: <id>` /
  `… 설치 취소됨: <id>` and installs nothing. Verified with a local Node
  server whose first request per endpoint trickles the body (512 bytes every
  60 ms) and whose later requests are fast: theme refresh → `취소` → status
  `원격 테마 새로고침 취소됨` (0 cards, then the fast retry loaded 2 themes);
  theme `받기` → `취소` → `원격 테마 받기 취소됨: aurora-a` with no
  `themes/aurora-a.json` (fast retry installed and Try-on'd `Aurora A`);
  plugin refresh → `취소` → `원격 플러그인 인덱스 새로고침 취소됨` (fast
  retry loaded 1 plugin); plugin 설치 → `취소` → `원격 플러그인 설치 취소됨:
  p1` with no `plugins/p1` folder (fast retry installed `Plugin One`).
  Unit tests cancel mid-transfer against a trickling TCP server and assert
  the error marker, prompt return (< 3 s), no cache fallback/cache write and
  no installed theme
- **Gallery** — a separate `momsory-themes` repository hosts `themes/*.json`, a
  GitHub Pages site renders previews, and the app fetches an `index.json`
  (cached offline). Downloads are counted through GitHub Release assets.
- **Share** — a contributor opens a PR; CI validates schema, contrast, size and
  duplicate names before a human review.

### Plugins

Plugins are local capability packages described by `plugin.json`; the catalog is
independent from installation so the market can show version, author, kind,
permissions and screenshots before install.

```json
{
  "id": "example-visualizer",
  "name": "Pulse Rings",
  "version": "0.1.0",
  "kind": "visualizer",
  "author": "momsory",
  "description": "Ring visualizer driven by audio bands.",
  "entry": "visualizer.js",
  "permissions": ["spectrum"],
  "sha256": "…"
}
```

- Kinds: `dsp` (WASM), `visualizer` (sandboxed JS or WASM), `action`
  (declarative menu action), `vumeter` (AIMP-compatible skin zip), `tool`
  (sandboxed JS declarative sidebar pages via `places`, capabilities via `may`).
- **Plugin Market** in-app: browse `momsory-plugins` index, view permissions,
  install / update / disable / uninstall. Updates are verified against hashes
  (and optionally signatures) before extraction into the user plugin folder.
  **Publisher keys** are delegated by the index: `delegations` entries
  `{ "publisher", "pubkey", "signature" }` are minisign signatures by a
  root-trusted key over `momsory-plugin-publisher-v1:<publisher>:<base64 .pub>`;
  a plugin entry with `"publisher": "<id>"` accepts signatures from any key
  delegated to that publisher (or a root key) and from no other publisher's
  keys. `revokedKeys` / `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` revoke delegated
  keys too; invalid delegations for the entry's publisher fail closed.
- Built-in plugins stay embedded; community plugins live in
  `%APPDATA%\com.momsory.desktop\plugins\<id>\` (or portable equivalent).
- Hosting/process mirrors the theme gallery: `momsory-plugins` repo, GitHub
  Pages index, Release asset downloads, PR validation + review.

## Next milestones

1. Variable-font axis selection for bundled theme fonts (font stacks +
   TTF/OTF/WOFF2/WOFF bundles, `style.textScale`, per-role `style.typeRoles`
   heading/body/caption and per-widget `style.widgetScales`
   sidebar/playlist/player/pages multipliers are implemented; variable fonts
   register at their default instance, and GPUI 0.3's `Font` has no variation
   axis API yet).
2. Keep the published `momsory-themes` and `momsory-plugins` indexes updated
   (new themes/plugins are added by PR; signing key for publisher `zagk` stays
   offline, root key delegates it in the index). Refreshed 2026-12-30:
   `momsory-themes` `48a0318` (adds `pine-ledger` + `revoked: []`),
   `momsory-plugins` `8c64628` (`revoked: []` + docs for `tool` kind and
   revocation; packages/signatures unchanged), both verified live against the
   default GitHub Pages URLs. New plugin packages still need the offline
   publisher key passphrase (the local `keys/momsory-publisher.key` is
   encrypted); `scripts/sign-plugin.ps1` is ready to sign ZIPs once the
   passphrase/key is available (tested with a throwaway key against
   `verify_plugin_signature` + `verify_plugin_signed_version`). `momsory-themes`
   `43373ac` (2026-12-30) adds the light `linen-grove` theme — 7 themes live,
   SHA-256 verified.
