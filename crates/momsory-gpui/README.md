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
  - **Theme Gallery**: 5 embedded palettes, live Try on / active state,
    recolors both the custom UI and `gpui-kit` semantic colors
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
- Real theme JSON loading / GitHub Pages gallery; only embedded palettes exist
- Real remote plugin installation; only local catalog + toggles exist

## Marketplace design (Glint-style)

### Themes

Themes are small, code-free JSON files (no scripts). They change the whole
window: app chrome, player card, fonts, corners, backgrounds and optional
motion. A palette is enough to start; missing colors are derived and text
contrast is corrected automatically.

```json
{
  "momsory": "theme",
  "version": 1,
  "name": "Neon Harbor",
  "author": "someone",
  "about": "Midnight harbor with pink and cyan neon.",
  "tags": ["dark", "neon", "synth"],
  "mode": "dark",
  "colors": {
    "bg": "#0d0819",
    "panel": "#191030",
    "panelAlt": "#221645",
    "border": "#39276a",
    "text": "#f3e9ff",
    "muted": "#b69fe0",
    "accent": "#ff6ad5",
    "accentAlt": "#36f9f6",
    "control": "#23184a",
    "onControl": "#f6ecff"
  },
  "player": { "skin": "aurora" }
}
```

- **Try on / Take it off** — preview live without saving; closing or taking it
  off restores the previous look.
- **Keep it** — saves the active theme and optional per-part choices.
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
