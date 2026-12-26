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
  folder grouping and counts
- Queue panel with click-to-play
- Glint-style market surfaces:
  - **Theme Gallery**: `themes/*.json` files (5 embedded built-ins, embedded with
    `include_str!`) plus user themes dropped into `<config dir>/themes/*.json`
    and reloaded from the gallery ("테마 새로고침"). Live **Try on** /
    **Keep it** / **Take it off** flow; kept theme persists in
    `<config dir>/gpui-state.json` (`activeTheme`) and is restored on restart.
    Applying a theme recolors both the custom UI and `gpui-kit` semantic
    colors. A theme needs only `bg`, `panel`, `text`, `accent` — the remaining
    10 colors (panelAlt, border, muted, accentAlt, control, …) are derived and
    mixed automatically (`ember-slate.json` exercises this).
  - **Plugin Market**: real local plugin catalog from `AppCore` with working
    enable/disable toggles, plus mock community-market cards

Measured on the development machine (debug build, 3-track fixture):

| State | Working set | Private |
| --- | --- | --- |
| Idle | ~70 MB | ~83 MB |
| Playing | ~79 MB | ~91 MB |

For comparison the Tauri build starts around 140 MB (WebView2 manager, GPU,
renderer, network, storage, crashpad) and grows past 400 MB after browsing
cover-heavy libraries.

## Not ported yet

- `SkinRenderer` (the declarative player skins) and the Skin Maker
- Library views beyond the simple list (grid, thumbnail tracks, drag reorder)
- Playlist views (gallery, thumbnail list, masonry, drag reorder, M3U menu)
- Options dialog, equalizer, VU meters, visualizer plugin host
- Tray, single instance, autostart, native dialogs, auto-updater, SMTC
- GitHub Pages remote theme gallery, theme mix-and-match, VS Code/terminal
  palette import (local theme JSON files already work)
- Real remote plugin installation; only local catalog + toggles exist

## Marketplace design (Glint-style)

### Themes

Themes are small, code-free JSON files (no scripts). They change the whole
window: app chrome, player card, fonts, corners, backgrounds and optional
motion. A theme only needs `bg`, `panel`, `text` and `accent`; missing colors
are derived by mixing (like Glint's theme files).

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
- **Mix parts** — colors from one theme, background from another, fonts from a
  third.
- **Import / Export** — single JSON file; also import VS Code / Windows Terminal
  color schemes into theme colors.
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
  (declarative menu action), `vumeter` (AIMP-compatible skin zip).
- **Plugin Market** in-app: browse `momsory-plugins` index, view permissions,
  install / update / disable / uninstall. Updates are verified against hashes
  (and optionally signatures) before extraction into the user plugin folder.
- Built-in plugins stay embedded; community plugins live in
  `%APPDATA%\com.momsory.desktop\plugins\<id>\` (or portable equivalent).
- Hosting/process mirrors the theme gallery: `momsory-plugins` repo, GitHub
  Pages index, Release asset downloads, PR validation + review.

## Next milestones

1. Port `SkinRenderer` to GPUI custom painting (Image/Text/Button/Slider/Knob/
   CoverArt/Spectrum/Animator/Container, anchors, skin JSON from `skin-core`).
2. Port library views + playlist views + drag reorder.
3. Port Skin Maker, options, EQ, plugin host and tray/updater integrations.
4. Theme JSON schema + gallery (try on / keep / import / share).
5. Plugin market (index, install, update, permissions).
