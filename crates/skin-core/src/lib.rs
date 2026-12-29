//! momsory skin format v1: typed model, binding/action catalog, semantic
//! validation with actionable diagnostics, canonical formatting and the
//! built-in demo skin. Everything here is AI-friendly: explicit JSON, stable
//! ids, deterministic output, no scripts.

pub mod bindings {
    #[derive(Debug, Clone, Copy)]
    pub struct BindingSpec {
        pub name: &'static str,
        /// For bindings: "text" | "boolean" | "number". For actions: "button" | "slider".
        pub kind: &'static str,
        pub description: &'static str,
    }

    pub const TEXT_BINDINGS: &[BindingSpec] = &[
        BindingSpec { name: "track.title", kind: "text", description: "Current track title; empty when no track is loaded." },
        BindingSpec { name: "track.artist", kind: "text", description: "Current track artist; empty when unknown." },
        BindingSpec { name: "track.album", kind: "text", description: "Current track album; empty when unknown." },
        BindingSpec { name: "track.fileName", kind: "text", description: "Current track file name including extension." },
        BindingSpec { name: "track.path", kind: "text", description: "Absolute path of the current track." },
        BindingSpec { name: "player.status", kind: "text", description: "\"playing\", \"paused\" or \"stopped\"." },
        BindingSpec { name: "player.positionText", kind: "text", description: "Elapsed time formatted as m:ss (interpolated)." },
        BindingSpec { name: "player.durationText", kind: "text", description: "Total time of the current track formatted as m:ss." },
        BindingSpec { name: "player.statusLabel", kind: "text", description: "Localized playback status label: 대기 / 재생 중 / 일시정지 / 정지." },
        BindingSpec { name: "player.volumeText", kind: "text", description: "Volume percentage rounded to an integer (0..100)." },
        BindingSpec { name: "track.artistAlbum", kind: "text", description: "Artist, followed by ' • Album' when album metadata exists." },
        BindingSpec { name: "track.location", kind: "text", description: "Relative folder path followed by the file name." },
        BindingSpec { name: "track.format", kind: "text", description: "Uppercase file extension of the current track (e.g. WAV, FLAC); empty when no track is loaded." },
    ];

    pub const BOOLEAN_BINDINGS: &[BindingSpec] = &[
        BindingSpec { name: "player.playing", kind: "boolean", description: "True while a track is playing." },
        BindingSpec { name: "player.paused", kind: "boolean", description: "True while playback is paused." },
        BindingSpec { name: "player.stopped", kind: "boolean", description: "True when playback is stopped." },
        BindingSpec { name: "player.queueEmpty", kind: "boolean", description: "True when the playlist contains no tracks." },
        BindingSpec { name: "player.shuffle", kind: "boolean", description: "True when shuffle mode is enabled." },
        BindingSpec { name: "player.eqEnabled", kind: "boolean", description: "True when the equalizer is enabled." },
        BindingSpec { name: "player.repeatActive", kind: "boolean", description: "True when repeat mode is 'all' or 'one'." },
        BindingSpec { name: "player.repeatOne", kind: "boolean", description: "True when repeat mode is 'one'." },
        BindingSpec { name: "player.libraryHidden", kind: "boolean", description: "True when the library pane is hidden." },
        BindingSpec { name: "player.playlistHidden", kind: "boolean", description: "True when the playlist pane is hidden." },
        BindingSpec { name: "player.eqOpen", kind: "boolean", description: "True while the equalizer panel is open." },
        BindingSpec { name: "player.replayGainActive", kind: "boolean", description: "True when ReplayGain mode is 'track' or 'album'." },
        BindingSpec { name: "player.hasTrack", kind: "boolean", description: "True when a current track is loaded." },
    ];

    pub const NUMBER_BINDINGS: &[BindingSpec] = &[
        BindingSpec { name: "player.positionMs", kind: "number", description: "Elapsed playback position in milliseconds (interpolated)." },
        BindingSpec { name: "player.durationMs", kind: "number", description: "Current track duration in milliseconds (0 without a track)." },
        BindingSpec { name: "player.volume", kind: "number", description: "Volume between 0 and 1." },
        BindingSpec { name: "player.queueLength", kind: "number", description: "Number of tracks in the playlist." },
    ];

    pub const ACTIONS: &[BindingSpec] = &[
        BindingSpec { name: "player.togglePlay", kind: "button", description: "Toggle play/pause; starts playback when stopped." },
        BindingSpec { name: "player.play", kind: "button", description: "Start or resume playback." },
        BindingSpec { name: "player.pause", kind: "button", description: "Pause playback if currently playing." },
        BindingSpec { name: "player.next", kind: "button", description: "Skip to the next track according to repeat/shuffle rules." },
        BindingSpec { name: "player.previous", kind: "button", description: "Previous track (restarts the current track after 3 seconds)." },
        BindingSpec { name: "player.stop", kind: "button", description: "Stop playback." },
        BindingSpec { name: "player.toggleShuffle", kind: "button", description: "Toggle shuffle mode." },
        BindingSpec { name: "player.cycleRepeat", kind: "button", description: "Cycle repeat mode: off -> all -> one." },
        BindingSpec { name: "player.toggleEq", kind: "button", description: "Open or close the equalizer panel." },
        BindingSpec { name: "player.toggleMute", kind: "button", description: "Mute the volume, or restore 70% when already muted." },
        BindingSpec { name: "player.cycleReplayGain", kind: "button", description: "Cycle ReplayGain mode: off -> track -> album." },
        BindingSpec { name: "ui.toggleLibrary", kind: "button", description: "Show or hide the library pane." },
        BindingSpec { name: "ui.togglePlaylist", kind: "button", description: "Show or hide the playlist pane." },
        BindingSpec { name: "ui.openLayout", kind: "button", description: "Open the screen layout preset menu." },
        BindingSpec { name: "ui.openOptions", kind: "button", description: "Open the Options dialog." },
        BindingSpec { name: "window.minimize", kind: "button", description: "Minimize the main window." },
        BindingSpec { name: "window.close", kind: "button", description: "Close the main window (hides to tray or exits according to the closeToTray setting)." },
        BindingSpec { name: "player.seek", kind: "slider", description: "Slider value action: seek to the value in milliseconds." },
        BindingSpec { name: "player.setVolume", kind: "slider", description: "Slider value action: set the volume (value 0..1)." },
    ];
}

mod validate;

pub mod builtin;
pub mod layout;
pub mod model;
pub mod preview;

pub use model::*;
pub use validate::{validate, Diagnostic};

use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine as _};

/// Parses skin JSON without semantic validation.
pub fn parse_skin(source: &str) -> Result<Skin, Vec<Diagnostic>> {
    // Tolerate a UTF-8 BOM from hand-edited (Notepad/PowerShell) skin.json files.
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    serde_json::from_str::<Skin>(source).map_err(|error| {
        vec![Diagnostic::with_hint(
            "PARSE_ERROR",
            format!("line {} column {}", error.line(), error.column()),
            error.to_string(),
            "Check JSON syntax, field names (camelCase) and value types. Run `skin inspect` for the widget/field catalog.",
        )]
    })
}

/// Parses and semantically validates skin JSON. When `base_dir` is provided
/// (a skin folder), referenced asset files are checked on disk as well.
pub fn validate_skin(source: &str, base_dir: Option<&Path>) -> Result<Skin, Vec<Diagnostic>> {
    let skin = parse_skin(source)?;
    let diagnostics = validate::validate(&skin, base_dir);
    if diagnostics.is_empty() {
        Ok(skin)
    } else {
        Err(diagnostics)
    }
}

/// Counts all elements in the tree, including nested container children.
pub fn count_elements(elements: &[Element]) -> usize {
    elements
        .iter()
        .map(|element| 1 + element.children().map(count_elements).unwrap_or(0))
        .sum()
}

/// Deterministic canonical formatting (2-space indentation, sorted maps,
/// trailing newline).
pub fn format_skin(skin: &Skin) -> String {
    let mut text = serde_json::to_string_pretty(skin).unwrap_or_default();
    text.push('\n');
    text
}

/// Machine-readable catalog for AI agents and the skin editor.
pub fn catalog() -> serde_json::Value {
    use bindings::{ACTIONS, BOOLEAN_BINDINGS, NUMBER_BINDINGS, TEXT_BINDINGS};
    use serde_json::json;

    fn specs(list: &[bindings::BindingSpec]) -> Vec<serde_json::Value> {
        list.iter()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "kind": spec.kind,
                    "description": spec.description,
                })
            })
            .collect()
    }

    json!({
        "formatVersion": FORMAT_VERSION,
        "idPattern": "^[a-z0-9][a-z0-9-]{1,63}$",
        "elementIdPattern": "^[a-z0-9][a-z0-9-]{0,63}$",
        "conventions": {
            "json": "camelCase field names; unknown fields are rejected.",
            "layout": "Tree of absolutely positioned elements: top-level rect = [x, y, width, height] in skin pixels; Container children use [x, y, width, height] relative to the container's top-left and must stay inside it. Sibling order is z-order (later siblings draw on top); a container draws before (under) its children. Max 8 nesting levels and 512 elements total.",
            "anchor": "Every element accepts optional anchor: an array of edges from [\"left\", \"top\", \"right\", \"bottom\"] (default [\"left\", \"top\"]). When the parent (skin root or container) is resized: a single edge pins the element to that edge (size unchanged); left+right (or top+bottom) stretches the element along that axis; neither edge centers it on that axis ([] centers on both axes). rect values are authored for the parent's current size; `skin preview --size WxH` re-flows anchors for another root size.",
            "responsive": "Optional skin-level boolean `responsive` (default true; `true` is omitted from canonical JSON, set false for a fixed-size skin). When true the app stretches the skin root width to the available stage width (never below size.width) and re-flows top-level elements with the anchor rules before drawing; nested containers then re-flow their own children. The root height stays size.height so the playlist keeps the rest of the stage. Preview any target size with `skin preview --size WxH`.",
            "chrome": "Optional surrounding-UI theming. Omit `chrome` and `chromePalette` to auto-derive the chrome palette from theme.colors when the skin is applied. `chrome` can be \"default\" (plain dark Modern chrome) or \"odyssey\" (cream synth-paper preset). `chromePalette` adds explicit colors for the UI around the player panel (library sidebar, playlist, options dialog, confirm dialog, right-click menu, toast): { panel, panelAlt, text, muted, border, control, onControl, accent, accentAlt } as CSS colors; it overrides `chrome` and auto-derivation. Does not change the skin's own elements.",
            "theme": "Every color/font field takes a token name from theme.colors / theme.fonts, never a raw CSS value. Exception: Text style.color also accepts literal CSS colors (#rgb, #rrggbb, #rrggbbaa, rgb(), rgba()), and Text style.fontSize is a px number (4-200) overriding the font token size.",
            "resources": "resources maps kebab-case keys to { src } paths relative to the skin folder (svg, png, jpg, jpeg, webp, gif, bmp). No absolute paths or '..'.",
            "skins": "User skins live in <app config>/skins/<id>/skin.json and assets; folder name must equal the skin id.",
        },
        "widgets": {
            "Image": {
                "purpose": "Static picture, 9-slice scalable frame, or flat color rectangle.",
                "required": ["id", "rect"],
                "optional": ["resource", "color", "opacity", "radius", "inset", "anchor"],
                "notes": "Provide resource (resources key) or color (theme.colors token). inset: [left, top, right, bottom] in source pixels enables 9-slice scaling: corners stay pixel-sized, edges/center stretch (requires resource)."
            },
            "Text": {
                "purpose": "Single-line text with ellipsis, either bound to live data or static.",
                "required": ["id", "rect"],
                "optional": ["bind", "text", "fallback", "style", "anchor"],
                "styleFields": ["font", "fontSize", "color", "align", "letterSpacing", "uppercase", "opacity"],
                "notes": "bind is a text binding; fallback is shown when the bound value is empty. align: left|center|right. fontSize overrides the font token size in px (4-200). color is a theme color token or a literal CSS color like #ffcc00 / rgb(255, 204, 0) applied to this element only."
            },
            "Button": {
                "purpose": "Clickable image button with optional resource swaps and binding-driven states.",
                "required": ["id", "rect", "resource", "action"],
                "optional": ["hoverResource", "pressedResource", "disabledResource", "alternate", "tooltip", "disabledWhen", "activeWhen", "anchor"],
                "notes": "alternate = { when: <boolean binding>, resource: <resource key> } overrides the icon while `when` is true (e.g. play -> pause). When disabled and disabledResource is set it replaces the icon instead of dimming. action is a button action."
            },
            "Slider": {
                "purpose": "Interactive value slider for seeking or volume.",
                "required": ["id", "rect", "bind", "action"],
                "optional": ["maxBind", "style", "anchor"],
                "styleFields": ["trackColor", "fillColor", "thumbColor", "thumbSize", "trackHeight", "trackResource", "fillResource", "thumbResource"],
                "notes": "Seek: bind player.positionMs, maxBind player.durationMs, action player.seek. Volume: bind player.volume, action player.setVolume (no maxBind). Image styles: trackResource fills the rect, fillResource is clipped to the current ratio (uses full rect height), thumbResource replaces the vector thumb (thumbSize or rect height in px); missing images fall back or are omitted."
            },
            "SeekBar": {
                "purpose": "Alias of Slider restricted to seeking.",
                "required": ["id", "rect", "bind", "maxBind", "action"],
                "optional": ["style", "anchor"],
                "styleFields": ["trackColor", "fillColor", "thumbColor", "thumbSize", "trackHeight", "trackResource", "fillResource", "thumbResource"],
                "notes": "Must use bind player.positionMs, maxBind player.durationMs, action player.seek. Supports the same image resources as Slider."
            },
            "Knob": {
                "purpose": "Rotary knob for volume or seeking; drag vertically, use the mouse wheel, or arrow keys.",
                "required": ["id", "rect", "bind", "action"],
                "optional": ["maxBind", "style", "anchor"],
                "styleFields": ["trackColor", "fillColor", "thumbColor", "trackHeight", "trackResource", "capResource"],
                "notes": "Seek: bind player.positionMs, maxBind player.durationMs, action player.seek. Volume: bind player.volume, action player.setVolume (no maxBind). trackColor = arc track, fillColor = value arc/indicator, thumbColor = knob cap; trackHeight = ring thickness in pixels. Image styles: trackResource = dial backdrop under the arc, capResource = center cap image (clipped to a circle; replaces the vector cap while arc/indicator stay live)."
            },
            "CoverArt": {
                "purpose": "Album art of the current track's folder; built-in placeholder when no image exists.",
                "required": ["id", "rect"],
                "optional": ["radius", "anchor"],
                "notes": "Automatically shows the current track's auto-detected folder cover."
            },
            "Spectrum": {
                "purpose": "Live spectrum visualizer fed by the Rust FFT worker.",
                "required": ["id", "rect"],
                "optional": ["bars", "style", "anchor"],
                "styleFields": ["lowColor", "highColor", "gap"],
                "notes": "bars: 8..=64 (default 24). Only streams data while playing."
            },
            "VuMeter": {
                "purpose": "Segmented LED VU meter driven by stereo left/right audio levels with peak hold.",
                "required": ["id", "rect"],
                "optional": ["segments", "channels", "orientation", "style", "anchor"],
                "styleFields": ["lowColor", "midColor", "highColor", "offColor", "peakColor", "gap", "peakHold"],
                "notes": "segments 4..=32 (default 12). channels: mono|stereo (default stereo: horizontal stacks L/R rows, vertical places L/R columns). orientation: horizontal fills segments left-to-right (default), vertical fills bottom-to-top. Colors are theme tokens: low 0..60%, mid 60..85%, high 85..100%, off unlit segments, peak hold marker (defaults to highColor). gap in pixels (default 2); peakHold defaults to true."
            },
            "Animator": {
                "purpose": "Frame-by-frame sprite animation from a horizontal sprite strip resource (e.g. bouncing EQ bars).",
                "required": ["id", "rect", "resource", "frames"],
                "optional": ["fps", "loop", "playWhen", "anchor"],
                "notes": "resource is a single image strip of `frames` (2..=64) equal-width frames laid out left to right. fps 1..=60 (default 12). loop defaults to true. playWhen is a boolean binding: frame 0 is shown while it is false."
            },
            "Container": {
                "purpose": "Layout group: holds child elements in coordinates relative to the container's top-left; containers can nest.",
                "required": ["id", "rect", "children"],
                "optional": ["anchor", "clip", "radius"],
                "notes": "children is an array of elements (all widget types, including Container). Child rects must stay inside the container. clip defaults to true (children are cut at the container bounds; radius > 0 rounds the clip); set clip: false to let children draw outside. Element ids must be unique across the whole skin, including nested children."
            }
        },
        "textBindings": specs(TEXT_BINDINGS),
        "booleanBindings": specs(BOOLEAN_BINDINGS),
        "numberBindings": specs(NUMBER_BINDINGS),
        "actions": specs(ACTIONS),
    })
}

pub fn mime_for_path(path: &str) -> &'static str {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Encodes asset bytes as a `data:` URL usable directly in the WebView.
pub fn data_url(path: &str, bytes: &[u8]) -> String {
    format!("data:{};base64,{}", mime_for_path(path), STANDARD.encode(bytes))
}

/// Decodes a base64 `data:` URL (as produced by `data_url`) back to bytes.
pub fn decode_data_url(url: &str) -> Result<Vec<u8>, String> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| "not a data URL".to_string())?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "malformed data URL".to_string())?;
    if !meta.ends_with(";base64") {
        return Err("only base64 data URLs are supported".to_string());
    }
    STANDARD
        .decode(payload)
        .map_err(|error| format!("invalid base64 payload: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top_level_rect(skin: &Skin, id: &str) -> [f32; 4] {
        skin.elements
            .iter()
            .find(|element| element.id() == id)
            .map(|element| element.rect())
            .unwrap_or_else(|| panic!("missing element {id}"))
    }

    #[test]
    fn builtin_modern_template_is_valid_and_deterministic() {
        let skin =
            validate_skin(builtin::MODERN_TEMPLATE_JSON, None).expect("modern template must be valid");
        assert_eq!(skin.id, "modern");
        assert!(skin.responsive, "modern template uses the default responsive mode");
        assert_eq!(skin.chrome.as_deref(), Some("default"));
        assert_eq!((skin.size.width, skin.size.height), (768.0, 281.0));
        // Wide: horizontal anchors stretch the card like the Modern default panel.
        let mut wide = skin.clone();
        layout::resize_skin(&mut wide, 1024.0, 281.0);
        assert_eq!(top_level_rect(&wide, "background"), [0.0, 0.0, 1024.0, 281.0]);
        assert_eq!(top_level_rect(&wide, "title"), [159.0, 65.0, 618.0, 31.0]);
        assert_eq!(top_level_rect(&wide, "seek"), [79.0, 188.0, 866.0, 18.0]);
        assert_eq!(top_level_rect(&wide, "time-total"), [957.0, 188.0, 44.0, 17.0]);
        assert_eq!(top_level_rect(&wide, "play"), [69.0, 216.0, 50.0, 50.0]);
        assert_eq!(top_level_rect(&wide, "cover"), [25.0, 37.0, 112.0, 112.0]);
        assert_eq!(top_level_rect(&wide, "spectrum"), [799.0, 54.0, 200.0, 78.0]);
        assert_eq!(top_level_rect(&wide, "right-controls"), [627.0, 224.0, 374.0, 34.0]);
        assert_eq!(top_level_rect(&wide, "stage-controls"), [863.0, 4.0, 154.0, 24.0]);
        // Tall (player dock dragged down): Now Playing stays vertically centered
        // while transport controls stay pinned to the bottom, matching Modern.
        let mut tall = skin.clone();
        layout::resize_skin(&mut tall, 768.0, 430.0);
        assert_eq!(top_level_rect(&tall, "background"), [0.0, 0.0, 768.0, 430.0]);
        assert_eq!(top_level_rect(&tall, "cover"), [25.0, 111.5, 112.0, 112.0]);
        assert_eq!(top_level_rect(&tall, "title"), [159.0, 139.5, 362.0, 31.0]);
        assert_eq!(top_level_rect(&tall, "spectrum"), [543.0, 128.5, 200.0, 78.0]);
        assert_eq!(top_level_rect(&tall, "transport-divider"), [1.0, 320.0, 766.0, 1.0]);
        assert_eq!(top_level_rect(&tall, "seek"), [79.0, 337.0, 610.0, 18.0]);
        assert_eq!(top_level_rect(&tall, "play"), [69.0, 365.0, 50.0, 50.0]);
        assert_eq!(top_level_rect(&tall, "right-controls"), [371.0, 373.0, 374.0, 34.0]);
        assert_eq!(top_level_rect(&tall, "stage-controls"), [607.0, 4.0, 154.0, 24.0]);
        let formatted = format_skin(&skin);
        let reparsed = parse_skin(&formatted).expect("formatted skin must parse");
        assert_eq!(skin, reparsed, "fmt -> parse must be lossless");
        assert_eq!(formatted, format_skin(&reparsed), "fmt must be idempotent");
    }

    #[test]
    fn odyssey_builtin_skin_is_valid_and_renders() {
        let skin = validate_skin(builtin::ODYSSEY_JSON, None).expect("odyssey skin must be valid");
        assert_eq!(skin.id, "odyssey");
        assert!(skin.responsive, "responsive is the default for every skin");
        assert_eq!(skin.chrome.as_deref(), Some("odyssey"));
        assert_eq!(skin.size.width, 560.0);
        assert_eq!(skin.size.height, 236.0);
        assert_eq!(skin.elements.len(), 41);
        // Responsive anchors stretch the middle modules and keep the right
        // module cluster pinned to the right edge; height remains 236.
        let mut wide = skin.clone();
        layout::resize_skin(&mut wide, 767.0, 236.0);
        assert_eq!(top_level_rect(&wide, "bg"), [0.0, 0.0, 767.0, 236.0]);
        assert_eq!(top_level_rect(&wide, "stage-controls"), [667.0, 4.0, 92.0, 26.0]);
        assert_eq!(top_level_rect(&wide, "mod-display"), [12.0, 12.0, 126.0, 188.0]);
        assert_eq!(top_level_rect(&wide, "mod-program"), [148.0, 12.0, 455.0, 86.0]);
        assert_eq!(top_level_rect(&wide, "mod-transport"), [148.0, 106.0, 455.0, 94.0]);
        assert_eq!(top_level_rect(&wide, "mod-output"), [613.0, 12.0, 82.0, 188.0]);
        assert_eq!(top_level_rect(&wide, "mod-faders"), [703.0, 12.0, 52.0, 188.0]);
        assert_eq!(top_level_rect(&wide, "title"), [158.0, 31.0, 433.0, 26.0]);
        assert_eq!(top_level_rect(&wide, "file"), [509.0, 77.0, 84.0, 12.0]);
        assert_eq!(top_level_rect(&wide, "seek"), [200.0, 127.0, 347.0, 14.0]);
        assert_eq!(top_level_rect(&wide, "time-total"), [559.0, 127.0, 34.0, 12.0]);
        assert_eq!(top_level_rect(&wide, "btn-eq"), [565.0, 165.0, 24.0, 24.0]);
        assert_eq!(top_level_rect(&wide, "tab-red"), [573.0, 17.0, 20.0, 9.0]);
        assert_eq!(top_level_rect(&wide, "brand"), [635.0, 214.0, 120.0, 16.0]);
        let assets: std::collections::BTreeMap<String, Vec<u8>> = builtin::odyssey_assets()
            .into_iter()
            .map(|(src, content)| (src.to_string(), content.as_bytes().to_vec()))
            .collect();
        assert_eq!(assets.len(), 16);
        for resource in skin.resources.values() {
            assert!(assets.contains_key(&resource.src), "missing asset {}", resource.src);
        }
        let png = preview::render_preview(&skin, &assets, 1.0).expect("render odyssey preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let ids: Vec<&str> = builtin::builtin_skins().iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec!["odyssey"]);
        let templates: Vec<&str> = builtin::builtin_templates().iter().map(|(id, _)| *id).collect();
        assert_eq!(templates, vec!["modern"]);
        assert_eq!(builtin::builtin_assets("odyssey").len(), 16);
        assert_eq!(builtin::builtin_assets("modern").len(), 22);
        assert_eq!(builtin::builtin_assets("classic-demo").len(), 0);
    }

    #[test]
    fn invalid_skin_reports_actionable_diagnostics() {
        let source = r##"{
          "formatVersion": 1,
          "id": "bad-skin",
          "name": "Bad",
          "size": { "width": 300, "height": 150 },
          "theme": { "colors": { "accent": "#ffa42b" }, "fonts": { "title": "700 16px sans-serif" } },
          "resources": {},
          "elements": [
            { "type": "Text", "id": "dup", "rect": [0, 0, 100, 20], "bind": "track.bogus",
              "style": { "color": "nope", "font": "missing" } },
            { "type": "Text", "id": "dup", "rect": [250, 140, 100, 20], "text": "hi",
              "style": { "color": "accent" } },
            { "type": "Button", "id": "play", "rect": [10, 10, 40, 40], "resource": "nope",
              "action": "player.seek" },
            { "type": "Slider", "id": "volume", "rect": [10, 60, 100, 10], "bind": "player.positionMs",
              "maxBind": "player.durationMs", "action": "player.setVolume" }
          ]
        }"##;
        let diagnostics = validate_skin(source, None).expect_err("must be invalid");
        let codes: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
        for expected in [
            "UNKNOWN_BINDING",
            "UNKNOWN_COLOR_TOKEN",
            "UNKNOWN_FONT_TOKEN",
            "DUPLICATE_ELEMENT_ID",
            "RECT_OUT_OF_BOUNDS",
            "UNKNOWN_RESOURCE",
            "ACTION_KIND_MISMATCH",
            "SLIDER_BINDING_MISMATCH",
        ] {
            assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
        }
        // Every diagnostic carries a JSON path and a hint.
        for diagnostic in &diagnostics {
            assert!(!diagnostic.path.is_empty(), "missing path: {diagnostic:?}");
            assert!(diagnostic.hint.is_some(), "missing hint: {diagnostic:?}");
        }
    }

    #[test]
    fn unknown_fields_and_bad_json_are_parse_errors() {
        let unknown = r#"{ "formatVersion": 1, "id": "x-skin", "name": "X", "size": {"width":300,"height":150}, "theme": {"colors": {}, "fonts": {}}, "elements": [], "surprise": true }"#;
        let error = validate_skin(unknown, None).unwrap_err();
        assert_eq!(error[0].code, "PARSE_ERROR");
        assert!(error[0].message.contains("surprise"), "{}", error[0].message);

        let bad_json = "{ not json";
        let error = validate_skin(bad_json, None).unwrap_err();
        assert_eq!(error[0].code, "PARSE_ERROR");

        // A UTF-8 BOM (Notepad / PowerShell -Encoding UTF8) is tolerated so a
        // hand-edited skin.json still parses and validates.
        let valid = r#"{ "formatVersion": 1, "id": "bom-skin", "name": "BOM", "size": {"width":300,"height":150}, "theme": {"colors": {}, "fonts": {}}, "elements": [] }"#;
        let with_bom = format!("\u{feff}{valid}");
        let skin = parse_skin(&with_bom).expect("BOM skin parses");
        assert_eq!(skin.id, "bom-skin");
        let modern_bom = format!("\u{feff}{}", builtin::MODERN_TEMPLATE_JSON);
        let modern = validate_skin(&modern_bom, None).expect("BOM modern skin validates");
        let plain = validate_skin(builtin::MODERN_TEMPLATE_JSON, None).expect("plain modern");
        assert_eq!(modern.id, plain.id);
    }

    #[test]
    fn missing_asset_is_reported_when_base_dir_is_given() {
        let source = r##"{
          "formatVersion": 1,
          "id": "asset-skin",
          "name": "Assets",
          "size": { "width": 300, "height": 150 },
          "theme": { "colors": { "accent": "#ffa42b" }, "fonts": {} },
          "resources": { "bg": { "src": "assets/does-not-exist.svg" } },
          "elements": [{ "type": "Image", "id": "bg", "rect": [0, 0, 300, 150], "resource": "bg" }]
        }"##;
        // Without a base dir only the structure is validated.
        assert!(validate_skin(source, None).is_ok());
        let diagnostics = validate_skin(source, Some(Path::new("."))).unwrap_err();
        assert!(diagnostics.iter().any(|d| d.code == "MISSING_ASSET"));
    }

    #[test]
    fn animator_and_disabled_resource_validate() {
        let source = r##"{
          "formatVersion": 1,
          "id": "anim-skin",
          "name": "Anim",
          "size": { "width": 200, "height": 100 },
          "theme": { "colors": { "accent": "#ffa42b" }, "fonts": {} },
          "resources": { "strip": { "src": "assets/strip.svg" }, "idle": { "src": "assets/idle.svg" } },
          "elements": [
            { "type": "Animator", "id": "spin", "rect": [10, 10, 40, 20], "resource": "strip",
              "frames": 6, "fps": 12, "loop": true, "playWhen": "player.playing" },
            { "type": "Button", "id": "play", "rect": [60, 10, 40, 40], "resource": "strip",
              "disabledResource": "idle", "action": "player.togglePlay", "disabledWhen": "player.queueEmpty" }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("animator skin should validate");
        assert_eq!(skin.elements.len(), 2);
        let formatted = format_skin(&skin);
        assert!(formatted.contains("\"playWhen\": \"player.playing\""));

        let bad = source
            .replace("\"frames\": 6", "\"frames\": 1")
            .replace("\"fps\": 12", "\"fps\": 200")
            .replace("player.playing", "player.bogus")
            .replace("\"disabledResource\": \"idle\"", "\"disabledResource\": \"missing\"");
        let diagnostics = validate_skin(&bad, None).expect_err("must be invalid");
        let codes: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
        for expected in [
            "INVALID_ANIMATOR_FRAMES",
            "INVALID_ANIMATOR_FPS",
            "UNKNOWN_BINDING",
            "UNKNOWN_RESOURCE",
        ] {
            assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
        }
    }

    #[test]
    fn image_inset_validation_and_preview() {
        let good = r##"{
          "formatVersion": 1, "id": "frame-skin", "name": "Frame",
          "size": { "width": 320, "height": 160 },
          "theme": { "colors": { "accent": "#ffa42b" }, "fonts": {} },
          "resources": { "frame": { "src": "assets/bg.svg" } },
          "elements": [
            { "type": "Image", "id": "frame", "rect": [10, 10, 300, 140], "resource": "frame", "inset": [20, 20, 20, 20] }
          ]
        }"##;
        let skin = validate_skin(good, None).expect("9-slice skin should validate");
        let builtin_assets: std::collections::BTreeMap<&str, &str> =
            builtin::modern_template_assets().into_iter().collect();
        let mut assets = std::collections::BTreeMap::new();
        assets.insert(
            "assets/bg.svg".to_string(),
            builtin_assets["assets/card-bg.svg"].as_bytes().to_vec(),
        );
        let png = preview::render_preview(&skin, &assets, 1.0).expect("render 9-slice preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);

        let too_large = good.replace("[20, 20, 20, 20]", "[200, 20, 200, 20]");
        let diagnostics = validate_skin(&too_large, None).expect_err("inset too large");
        assert!(diagnostics.iter().any(|d| d.code == "IMAGE_INSET_TOO_LARGE"));

        let negative = good.replace("[20, 20, 20, 20]", "[-1, 20, 20, 20]");
        let diagnostics = validate_skin(&negative, None).expect_err("negative inset");
        assert!(diagnostics.iter().any(|d| d.code == "INVALID_IMAGE_INSET"));

        let no_resource = good.replace("\"resource\": \"frame\", ", "");
        let diagnostics = validate_skin(&no_resource, None).expect_err("inset without resource");
        assert!(diagnostics.iter().any(|d| d.code == "IMAGE_INSET_NO_RESOURCE"));
    }

    #[test]
    fn preview_renders_png_for_builtin_skin() {
        let skin = validate_skin(builtin::MODERN_TEMPLATE_JSON, None).expect("builtin skin");
        let assets: std::collections::BTreeMap<String, Vec<u8>> = builtin::modern_template_assets()
            .into_iter()
            .map(|(src, content)| (src.to_string(), content.as_bytes().to_vec()))
            .collect();
        let png = preview::render_preview(&skin, &assets, 1.0).expect("render preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        assert!(png.len() > 8000, "preview PNG unexpectedly small: {}", png.len());

        let small = preview::render_preview(&skin, &assets, 0.5).expect("scaled preview");
        assert_eq!(&small[..4], &[0x89, b'P', b'N', b'G']);
        assert!(small.len() < png.len(), "half-scale PNG should be smaller");

        // Missing asset data is reported as an error, not a panic.
        let empty = std::collections::BTreeMap::new();
        assert!(preview::render_preview(&skin, &empty, 1.0).is_err());
    }

    #[test]
    fn knob_widget_validates_and_renders() {
        let source = r##"{
          "formatVersion": 1, "id": "knob-test", "name": "Knob Test",
          "size": { "width": 200, "height": 120 },
          "theme": { "colors": { "panel": "#121820", "accent": "#ffa42b", "text": "#ffffff" }, "fonts": {} },
          "elements": [
            { "type": "Knob", "id": "volume", "rect": [20, 20, 48, 48], "bind": "player.volume",
              "action": "player.setVolume", "style": { "trackColor": "panel", "fillColor": "accent", "thumbColor": "text", "trackHeight": 5 } },
            { "type": "Knob", "id": "seek", "rect": [90, 20, 48, 48], "bind": "player.positionMs",
              "maxBind": "player.durationMs", "action": "player.seek" }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("knob skin valid");
        let png = preview::render_preview(&skin, &std::collections::BTreeMap::new(), 1.0)
            .expect("render knob preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let formatted = format_skin(&skin);
        let reparsed = parse_skin(&formatted).expect("formatted knob skin parses");
        assert_eq!(skin, reparsed);

        let bad_action = source.replace("\"action\": \"player.setVolume\"", "\"action\": \"player.next\"");
        let diagnostics = validate_skin(&bad_action, None).expect_err("button action rejected for Knob");
        assert!(diagnostics.iter().any(|d| d.code == "ACTION_KIND_MISMATCH"));

        let bad_bind = source.replace(
            "\"bind\": \"player.volume\"",
            "\"bind\": \"player.positionMs\"",
        );
        let diagnostics = validate_skin(&bad_bind, None).expect_err("volume binding mismatch");
        assert!(diagnostics.iter().any(|d| d.code == "SLIDER_BINDING_MISMATCH"));
    }

    #[test]
    fn image_slider_and_knob_resources_validate_and_render() {
        let source = r##"{
          "formatVersion": 1, "id": "image-controls", "name": "Image Controls",
          "size": { "width": 220, "height": 130 },
          "theme": { "colors": { "panel": "#121820", "accent": "#ffa42b", "text": "#ffffff" }, "fonts": {} },
          "resources": {
            "track": { "src": "assets/track.svg" },
            "fill": { "src": "assets/fill.svg" },
            "thumb": { "src": "assets/thumb.svg" },
            "cap": { "src": "assets/cap.svg" }
          },
          "elements": [
            { "type": "Slider", "id": "vol", "rect": [20, 18, 180, 24], "bind": "player.volume", "action": "player.setVolume",
              "style": { "trackResource": "track", "fillResource": "fill", "thumbResource": "thumb", "thumbSize": 22 } },
            { "type": "Knob", "id": "knob", "rect": [80, 60, 56, 56], "bind": "player.volume", "action": "player.setVolume",
              "style": { "trackResource": "track", "capResource": "cap", "fillColor": "accent", "trackColor": "panel", "trackHeight": 4 } }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("image controls skin valid");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><rect width="16" height="16" rx="4" fill="#ffa42b"/></svg>"##;
        let assets: std::collections::BTreeMap<String, Vec<u8>> = [
            ("assets/track.svg", svg.to_vec()),
            ("assets/fill.svg", svg.to_vec()),
            ("assets/thumb.svg", svg.to_vec()),
            ("assets/cap.svg", svg.to_vec()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let png = preview::render_preview(&skin, &assets, 1.0).expect("render image controls");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let formatted = format_skin(&skin);
        assert!(formatted.contains("trackResource"));
        assert!(formatted.contains("capResource"));
        let reparsed = parse_skin(&formatted).expect("formatted image controls parse");
        assert_eq!(skin, reparsed);

        let bad_cap_on_slider = source.replace(
            "\"style\": { \"trackResource\": \"track\", \"fillResource\": \"fill\", \"thumbResource\": \"thumb\", \"thumbSize\": 22 }",
            "\"style\": { \"thumbResource\": \"thumb\", \"capResource\": \"cap\" }",
        );
        let diagnostics = validate_skin(&bad_cap_on_slider, None).expect_err("capResource rejected on Slider");
        assert!(diagnostics.iter().any(|d| d.code == "UNSUPPORTED_STYLE_RESOURCE"));

        let bad_thumb_on_knob = source.replace(
            "\"style\": { \"trackResource\": \"track\", \"capResource\": \"cap\", \"fillColor\": \"accent\", \"trackColor\": \"panel\", \"trackHeight\": 4 }",
            "\"style\": { \"thumbResource\": \"thumb\" }",
        );
        let diagnostics = validate_skin(&bad_thumb_on_knob, None).expect_err("thumbResource rejected on Knob");
        assert!(diagnostics.iter().any(|d| d.code == "UNSUPPORTED_STYLE_RESOURCE"));

        let unknown_resource = source.replace("\"capResource\": \"cap\"", "\"capResource\": \"missing\"");
        let diagnostics = validate_skin(&unknown_resource, None).expect_err("unknown cap resource rejected");
        assert!(diagnostics.iter().any(|d| d.code == "UNKNOWN_RESOURCE"));
    }

    #[test]
    fn vu_meter_validates_roundtrips_and_renders() {
        let source = r##"{
          "formatVersion": 1, "id": "vu-meter", "name": "VU Meter",
          "size": { "width": 200, "height": 100 },
          "theme": { "colors": { "green": "#56d98b", "amber": "#ffd166", "red": "#ff5c5c", "dim": "#203040", "peak": "#ffffff" }, "fonts": {} },
          "elements": [
            { "type": "VuMeter", "id": "vu", "rect": [12, 12, 176, 48], "segments": 16, "channels": "stereo", "orientation": "horizontal",
              "style": { "lowColor": "green", "midColor": "amber", "highColor": "red", "offColor": "dim", "peakColor": "peak", "gap": 2, "peakHold": true } },
            { "type": "VuMeter", "id": "vu-mono", "rect": [80, 66, 26, 28], "segments": 8, "channels": "mono", "orientation": "vertical" }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("vu meter skin valid");
        let png = preview::render_preview(&skin, &std::collections::BTreeMap::new(), 1.0)
            .expect("render vu meter preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let formatted = format_skin(&skin);
        assert!(formatted.contains("\"type\": \"VuMeter\""));
        assert!(formatted.contains("\"orientation\": \"vertical\""));
        let reparsed = parse_skin(&formatted).expect("formatted vu meter parses");
        assert_eq!(skin, reparsed);

        let bad_segments = source.replace("\"segments\": 16", "\"segments\": 40");
        let diagnostics = validate_skin(&bad_segments, None).expect_err("segments range validated");
        assert!(diagnostics.iter().any(|d| d.code == "INVALID_METER_SEGMENTS"));

        let bad_gap = source.replace("\"gap\": 2", "\"gap\": -1");
        let diagnostics = validate_skin(&bad_gap, None).expect_err("gap range validated");
        assert!(diagnostics.iter().any(|d| d.code == "INVALID_METER_GAP"));

        let bad_color = source.replace("\"lowColor\": \"green\"", "\"lowColor\": \"missing\"");
        let diagnostics = validate_skin(&bad_color, None).expect_err("meter color token validated");
        assert!(diagnostics.iter().any(|d| d.code == "UNKNOWN_COLOR_TOKEN"));
    }

    #[test]
    fn legacy_window_shape_is_ignored_and_dropped() {
        let source = r##"{
          "formatVersion": 1, "id": "shape-skin", "name": "Shape Skin",
          "size": { "width": 120, "height": 80 },
          "shape": { "type": "ellipse" },
          "theme": { "colors": { "paper": "#ffffff" }, "fonts": {} },
          "resources": { "mask": { "src": "assets/mask.svg" } },
          "elements": [ { "type": "Image", "id": "bg", "rect": [0, 0, 120, 80], "color": "paper" } ]
        }"##;
        let assets: std::collections::BTreeMap<String, Vec<u8>> = [(
            "assets/mask.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><circle cx="60" cy="40" r="36" fill="#ffffff"/></svg>"##.to_vec(),
        )]
        .into_iter()
        .collect();
        // The shape editor/runtime feature was removed, but skins saved with
        // the legacy `shape` field still load as rectangular windows.
        let skin = validate_skin(source, None).expect("legacy shape skin remains valid");
        assert!(skin.shape.is_some());
        let png = preview::render_preview(&skin, &assets, 1.0).expect("preview renders");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let formatted = format_skin(&skin);
        assert!(!formatted.contains("\"shape\""), "{formatted}");
        let reparsed = parse_skin(&formatted).expect("formatted skin parses");
        assert!(reparsed.shape.is_none());
    }

    #[test]
    fn catalog_lists_widgets_and_bindings() {
        let value = catalog();
        assert_eq!(value["formatVersion"], 1);
        for widget in [
            "Image", "Text", "Button", "Slider", "SeekBar", "Knob", "CoverArt", "Spectrum", "VuMeter",
            "Animator", "Container",
        ] {
            assert!(value["widgets"].get(widget).is_some(), "missing widget {widget}");
        }
        let text = value["textBindings"].as_array().expect("array");
        assert!(text.iter().any(|item| item["name"] == "track.title"));
        let actions = value["actions"].as_array().expect("array");
        assert!(actions.iter().any(|item| item["name"] == "player.seek" && item["kind"] == "slider"));
        assert!(actions.iter().any(|item| item["name"] == "ui.openOptions" && item["kind"] == "button"));
        assert!(value["conventions"]["anchor"].is_string(), "anchor conventions documented");
        let required = value["widgets"]["Container"]["required"].as_array().expect("array");
        assert!(required.iter().any(|item| item == "children"));
        let text_optional = value["widgets"]["Text"]["optional"].as_array().expect("array");
        assert!(text_optional.iter().any(|item| item == "anchor"));
        let text_style = value["widgets"]["Text"]["styleFields"]
            .as_array()
            .expect("styleFields");
        assert!(text_style.iter().any(|item| item == "fontSize"));
    }

    #[test]
    fn text_font_size_and_literal_color_validate_and_render() {
        let source = r##"{
          "formatVersion": 1, "id": "text-style-skin", "name": "Text Style",
          "size": { "width": 220, "height": 60 },
          "theme": { "colors": { "bg": "#000000", "ink": "#ffffff" }, "fonts": { "body": "500 13px sans-serif" } },
          "resources": {},
          "elements": [
            { "type": "Image", "id": "bg", "rect": [0, 0, 220, 60], "color": "bg" },
            { "type": "Text", "id": "big", "rect": [8, 8, 200, 44], "text": "MMMM",
              "style": { "font": "body", "fontSize": 32, "color": "#00ff00" } },
            { "type": "Text", "id": "token", "rect": [8, 48, 60, 10], "text": ".", "style": { "color": "ink" } }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("text style skin should validate");
        let big = skin
            .elements
            .iter()
            .find(|element| element.id() == "big")
            .expect("big text element");
        let Element::Text(big_element) = big else {
            panic!("expected a Text element");
        };
        let style = big_element.style.as_ref().expect("text style");
        assert_eq!(style.font_size, Some(32.0));
        assert_eq!(style.color.as_deref(), Some("#00ff00"));

        let green_pixels = |skin: &Skin| -> usize {
            let png = crate::preview::render_preview(skin, &std::collections::BTreeMap::new(), 1.0)
                .expect("render text style preview");
            let pixmap = resvg::tiny_skia::Pixmap::decode_png(&png).expect("decode preview PNG");
            pixmap
                .data()
                .chunks_exact(4)
                .filter(|pixel| pixel[1] > 150 && pixel[0] < 80 && pixel[2] < 80)
                .count()
        };
        let big_green = green_pixels(&skin);
        assert!(
            big_green > 150,
            "expected visible green text, got {big_green} pixels"
        );

        let mut default_size = skin.clone();
        let Element::Text(item) = default_size
            .elements
            .iter_mut()
            .find(|element| element.id() == "big")
            .expect("big text element")
        else {
            panic!("expected a Text element");
        };
        item.style.as_mut().expect("text style").font_size = None;
        let small_green = green_pixels(&default_size);
        assert!(
            big_green > small_green * 2,
            "fontSize override should enlarge rendered text ({big_green} vs {small_green})"
        );

        let bad = source.replace("\"fontSize\": 32", "\"fontSize\": 500");
        let diagnostics = validate_skin(&bad, None).expect_err("fontSize 500 must be rejected");
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "INVALID_FONT_SIZE"
                    && diagnostic.path.ends_with(".style.fontSize")
            }),
            "unexpected diagnostics: {diagnostics:?}"
        );
    }

    const NESTED_SKIN: &str = r##"{
      "formatVersion": 1, "id": "nested-skin", "name": "Nested",
      "size": { "width": 400, "height": 240 },
      "theme": { "colors": { "accent": "#ffa42b", "panel": "#121a23" }, "fonts": { "body": "500 13px sans-serif" } },
      "resources": { "go": { "src": "assets/go.svg" } },
      "elements": [
        { "type": "Image", "id": "bg", "rect": [0, 0, 400, 240], "color": "panel",
          "anchor": ["left", "top", "right", "bottom"] },
        { "type": "Container", "id": "panel", "rect": [20, 20, 360, 200],
          "anchor": ["left", "top", "right", "bottom"], "clip": true, "radius": 12,
          "children": [
            { "type": "Text", "id": "heading", "rect": [12, 12, 200, 20], "text": "Hi" },
            { "type": "Container", "id": "actions", "rect": [12, 140, 336, 48], "anchor": ["left", "bottom", "right"],
              "children": [
                { "type": "Button", "id": "go", "rect": [292, 4, 40, 40], "resource": "go", "action": "player.togglePlay", "anchor": ["right", "top"] }
              ] }
          ] }
      ]
    }"##;

    #[test]
    fn container_and_anchor_validate() {
        let skin = validate_skin(NESTED_SKIN, None).expect("nested skin should validate");
        assert_eq!(count_elements(&skin.elements), 5);
        assert_eq!(skin.elements[0].anchor().0.len(), 4);
        let panel = match &skin.elements[1] {
            Element::Container(item) => item,
            other => panic!("expected container, got {:?}", other.id()),
        };
        assert_eq!(panel.children.len(), 2);
        assert_eq!(panel.clip, Some(true));
        assert_eq!(panel.radius, Some(12.0));
        let actions = match &panel.children[1] {
            Element::Container(item) => item,
            other => panic!("expected nested container, got {:?}", other.id()),
        };
        assert_eq!(actions.anchor.0.len(), 3);
        assert_eq!(actions.children[0].id(), "go");

        // Canonical formatting: default anchor (["left", "top"]) is omitted, others are kept.
        let formatted = format_skin(&skin);
        assert_eq!(formatted.matches("\"anchor\"").count(), 4, "{formatted}");
        assert!(formatted.contains("\"children\""));
        let reparsed = parse_skin(&formatted).expect("formatted nested skin must parse");
        assert_eq!(skin, reparsed, "fmt -> parse must be lossless for containers");
        assert_eq!(formatted, format_skin(&reparsed), "fmt must be idempotent");

        // Child rects are checked against their container's bounds.
        let outside = NESTED_SKIN.replace("[292, 4, 40, 40]", "[320, 4, 40, 40]");
        let diagnostics = validate_skin(&outside, None).expect_err("child outside container");
        let out_of_bounds = diagnostics
            .iter()
            .find(|d| d.code == "RECT_OUT_OF_BOUNDS")
            .expect("RECT_OUT_OF_BOUNDS");
        assert!(
            out_of_bounds.path.contains("elements[1].children[1].children[0].rect"),
            "path: {}",
            out_of_bounds.path
        );

        // Element ids are unique across the whole tree, including container children.
        let duplicate = NESTED_SKIN.replace("\"id\": \"heading\"", "\"id\": \"go\"");
        let diagnostics = validate_skin(&duplicate, None).expect_err("duplicate nested id");
        assert!(diagnostics.iter().any(|d| d.code == "DUPLICATE_ELEMENT_ID"));

        // Duplicate anchor edges are reported with the nested path.
        let dup_anchor = NESTED_SKIN.replace(
            "\"anchor\": [\"right\", \"top\"]",
            "\"anchor\": [\"right\", \"top\", \"right\"]",
        );
        let diagnostics = validate_skin(&dup_anchor, None).expect_err("duplicate anchor edge");
        let dup = diagnostics
            .iter()
            .find(|d| d.code == "DUPLICATE_ANCHOR")
            .expect("DUPLICATE_ANCHOR");
        assert!(dup.path.ends_with(".anchor"), "path: {}", dup.path);

        // Invalid radius, unknown anchor edge and missing children are rejected too.
        let bad_radius = NESTED_SKIN.replace("\"radius\": 12", "\"radius\": -4");
        let diagnostics = validate_skin(&bad_radius, None).expect_err("negative radius");
        assert!(diagnostics.iter().any(|d| d.code == "INVALID_RADIUS"));

        let bad_edge = NESTED_SKIN.replace("[\"right\", \"top\"]", "[\"right\", \"middle\"]");
        let diagnostics = validate_skin(&bad_edge, None).expect_err("unknown anchor edge");
        assert_eq!(diagnostics[0].code, "PARSE_ERROR");

        let missing_children = r##"{
          "formatVersion": 1, "id": "no-children", "name": "X",
          "size": { "width": 200, "height": 100 },
          "theme": { "colors": {}, "fonts": {} },
          "elements": [{ "type": "Container", "id": "box", "rect": [0, 0, 50, 50] }]
        }"##;
        let diagnostics = validate_skin(missing_children, None).expect_err("children required");
        assert_eq!(diagnostics[0].code, "PARSE_ERROR");
    }

    #[test]
    fn container_depth_is_limited() {
        let mut value = serde_json::json!({
            "type": "Text", "id": "leaf", "rect": [0, 0, 20, 10], "text": "x"
        });
        for level in (0..10).rev() {
            value = serde_json::json!({
                "type": "Container",
                "id": format!("level-{level}"),
                "rect": [0, 0, 120, 60],
                "children": [value]
            });
        }
        let deep = serde_json::json!({
            "formatVersion": 1, "id": "deep-skin", "name": "Deep",
            "size": { "width": 120, "height": 60 },
            "theme": { "colors": {}, "fonts": {} },
            "elements": [value]
        });
        let diagnostics = validate_skin(&deep.to_string(), None).expect_err("too deep");
        assert!(
            diagnostics.iter().any(|d| d.code == "CONTAINER_TOO_DEEP"),
            "{diagnostics:?}"
        );
    }

    const ANCHOR_SKIN: &str = r##"{
      "formatVersion": 1, "id": "anchor-skin", "name": "Anchors",
      "size": { "width": 400, "height": 240 },
      "theme": { "colors": { "c": "#ffffff" }, "fonts": {} },
      "resources": { "dot": { "src": "assets/dot.svg" } },
      "elements": [
        { "type": "Image", "id": "bg", "rect": [0, 0, 400, 240], "color": "c",
          "anchor": ["left", "top", "right", "bottom"] },
        { "type": "Container", "id": "panel", "rect": [20, 20, 200, 100],
          "anchor": ["left", "top", "right", "bottom"],
          "children": [
            { "type": "Image", "id": "fill", "rect": [0, 0, 200, 100], "color": "c",
              "anchor": ["left", "top", "right", "bottom"] },
            { "type": "Button", "id": "pin", "rect": [160, 70, 30, 20], "resource": "dot",
              "action": "player.togglePlay", "anchor": ["right", "bottom"] },
            { "type": "Text", "id": "center", "rect": [90, 40, 20, 20], "text": "c", "anchor": [] },
            { "type": "Text", "id": "fixed", "rect": [5, 5, 40, 10], "text": "f" }
          ] }
      ]
    }"##;

    #[test]
    fn anchor_layout_reflows_children() {
        use crate::layout::{anchored_rect, resize_children, resize_skin};

        // Pure anchor math: edges, stretch, centering and minimum size.
        let all = Anchor(vec![
            AnchorEdge::Left,
            AnchorEdge::Right,
            AnchorEdge::Top,
            AnchorEdge::Bottom,
        ]);
        assert_eq!(
            anchored_rect([10.0, 10.0, 20.0, 20.0], &all, (100.0, 100.0), (150.0, 120.0)),
            [10.0, 10.0, 70.0, 40.0]
        );
        let right_top = Anchor(vec![AnchorEdge::Right, AnchorEdge::Top]);
        assert_eq!(
            anchored_rect([10.0, 10.0, 20.0, 20.0], &right_top, (100.0, 100.0), (150.0, 120.0)),
            [60.0, 10.0, 20.0, 20.0]
        );
        let centered = Anchor(vec![]);
        assert_eq!(
            anchored_rect([10.0, 10.0, 20.0, 20.0], &centered, (100.0, 100.0), (150.0, 120.0)),
            [35.0, 20.0, 20.0, 20.0]
        );
        // Shrinking below the element size keeps a positive size (min 1px).
        assert_eq!(
            anchored_rect([0.0, 0.0, 20.0, 20.0], &all, (100.0, 100.0), (50.0, 50.0)),
            [0.0, 0.0, 1.0, 1.0]
        );
        // Default anchor (left/top) never moves.
        let default = Anchor::default();
        assert_eq!(
            anchored_rect([10.0, 10.0, 20.0, 20.0], &default, (100.0, 100.0), (200.0, 200.0)),
            [10.0, 10.0, 20.0, 20.0]
        );

        // Full root resize: top-level anchors re-flow, and nested containers
        // propagate the size change to their own anchored children.
        let mut skin = validate_skin(ANCHOR_SKIN, None).expect("anchor skin should validate");
        resize_skin(&mut skin, 520.0, 300.0);
        assert_eq!((skin.size.width, skin.size.height), (520.0, 300.0));
        assert_eq!(skin.elements[0].rect(), [0.0, 0.0, 520.0, 300.0]);
        assert_eq!(skin.elements[1].rect(), [20.0, 20.0, 320.0, 160.0]);
        let children = skin.elements[1].children().expect("panel children");
        assert_eq!(children[0].rect(), [0.0, 0.0, 320.0, 160.0], "stretch fill");
        assert_eq!(children[1].rect(), [280.0, 130.0, 30.0, 20.0], "right/bottom pin");
        assert_eq!(children[2].rect(), [150.0, 70.0, 20.0, 20.0], "centered");
        assert_eq!(children[3].rect(), [5.0, 5.0, 40.0, 10.0], "default left/top stays");
        assert!(validate(&skin, None).is_empty(), "resized layout must stay valid");

        // resize_children is a no-op when sizes match.
        let before = skin.clone();
        let mut same = skin.elements[1].children().unwrap().to_vec();
        resize_children(&mut same, (320.0, 160.0), (320.0, 160.0));
        assert_eq!(same, skin.elements[1].children().unwrap());
        assert_eq!(skin, before);
    }

    #[test]
    fn responsive_defaults_true_and_false_roundtrips_with_chrome_theme() {
        let base = r##"{
          "formatVersion": 1, "id": "resp-skin", "name": "Responsive",
          "size": { "width": 400, "height": 200 },
          "theme": { "colors": { "bg": "#101010" }, "fonts": {} },
          "elements": [
            { "type": "Image", "id": "bg", "rect": [0, 0, 400, 200], "color": "bg",
              "anchor": ["left", "top", "right", "bottom"] }
          ]
        }"##;
        let defaulted = parse_skin(base).expect("skin without responsive parses");
        assert!(defaulted.responsive, "responsive defaults to true");
        assert_eq!(defaulted.chrome, None);
        let formatted_default = format_skin(&defaulted);
        assert!(!formatted_default.contains("\"responsive\""), "{formatted_default}");
        assert!(!formatted_default.contains("\"chrome\""), "{formatted_default}");
        assert_eq!(formatted_default, format_skin(&parse_skin(&formatted_default).unwrap()));

        let fixed_json = base.replace(
            "\"size\": { \"width\": 400, \"height\": 200 },",
            "\"size\": { \"width\": 400, \"height\": 200 }, \"responsive\": false,",
        );
        let fixed = validate_skin(&fixed_json, None).expect("fixed skin validates");
        assert!(!fixed.responsive);
        let formatted_fixed = format_skin(&fixed);
        assert!(formatted_fixed.contains("\"responsive\": false"), "{formatted_fixed}");
        assert_eq!(fixed, parse_skin(&formatted_fixed).expect("formatted fixed skin parses"));
        assert_eq!(formatted_fixed, format_skin(&fixed));

        // `responsive: true` still parses and canonical formatting omits the default.
        let explicit_true = base.replace(
            "\"size\": { \"width\": 400, \"height\": 200 },",
            "\"size\": { \"width\": 400, \"height\": 200 }, \"responsive\": true, \"chrome\": \"odyssey\",",
        );
        let themed = validate_skin(&explicit_true, None).expect("themed skin validates");
        assert!(themed.responsive);
        assert_eq!(themed.chrome.as_deref(), Some("odyssey"));
        let formatted = format_skin(&themed);
        assert!(!formatted.contains("\"responsive\""), "{formatted}");
        assert!(formatted.contains("\"chrome\": \"odyssey\""), "{formatted}");
        assert_eq!(themed, parse_skin(&formatted).expect("formatted themed skin parses"));
        assert_eq!(formatted, format_skin(&parse_skin(&formatted).unwrap()));

        let known_default = base.replace(
            "\"size\": { \"width\": 400, \"height\": 200 },",
            "\"size\": { \"width\": 400, \"height\": 200 }, \"chrome\": \"default\",",
        );
        let plain = validate_skin(&known_default, None).expect("default chrome preset validates");
        assert_eq!(plain.chrome.as_deref(), Some("default"));

        let unknown = base.replace(
            "\"size\": { \"width\": 400, \"height\": 200 },",
            "\"size\": { \"width\": 400, \"height\": 200 }, \"chrome\": \"neon\",",
        );
        let diagnostics = validate_skin(&unknown, None).expect_err("unknown chrome preset is rejected");
        assert!(diagnostics.iter().any(|item| item.code == "UNKNOWN_CHROME_THEME" && item.path == "$.chrome"), "{diagnostics:?}");

        // Resizing the root horizontally re-flows anchored top-level elements; height stays authored.
        let mut resized = themed.clone();
        layout::resize_skin(&mut resized, 720.0, 200.0);
        assert_eq!(resized.elements[0].rect(), [0.0, 0.0, 720.0, 200.0]);
    }

    #[test]
    fn chrome_palette_roundtrips_and_validates_colors() {
        let base = r##"{
          "formatVersion": 1, "id": "palette-skin", "name": "Palette",
          "size": { "width": 400, "height": 200 },
          "theme": { "colors": { "bg": "#101010", "text": "#ffffff", "accent": "#33aaff", "accent-hot": "#ff6600" }, "fonts": {} },
          "chromePalette": {
            "panel": "#112233", "panelAlt": "#1a2b3c", "text": "#eef4fb",
            "muted": "#8a9bad", "border": "#26394c", "control": "#182838",
            "onControl": "#fff4dc", "accent": "#33aaff", "accentAlt": "#ff6600"
          },
          "elements": [
            { "type": "Image", "id": "bg", "rect": [0, 0, 400, 200], "color": "bg" }
          ]
        }"##;
        let skin = validate_skin(base, None).expect("custom chrome palette validates");
        let palette = skin.chrome_palette.as_ref().expect("palette stored");
        assert_eq!(palette.panel, "#112233");
        assert_eq!(palette.panel_alt, "#1a2b3c");
        assert_eq!(palette.on_control, "#fff4dc");
        assert_eq!(palette.accent_alt, "#ff6600");
        let formatted = format_skin(&skin);
        assert!(formatted.contains("\"chromePalette\""), "{formatted}");
        assert!(formatted.contains("\"panelAlt\": \"#1a2b3c\""), "{formatted}");
        assert!(formatted.contains("\"accentAlt\": \"#ff6600\""), "{formatted}");
        let reparsed = parse_skin(&formatted).expect("formatted palette skin parses");
        assert_eq!(reparsed, skin);
        assert_eq!(formatted, format_skin(&reparsed));

        let bad = base.replace("#112233", "not-a-color");
        let diagnostics = validate_skin(&bad, None).expect_err("invalid palette color is rejected");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "INVALID_CHROME_PALETTE_COLOR" && d.path == "$.chromePalette.panel"),
            "{diagnostics:?}"
        );
        let missing = base.replace("\"panel\": \"#112233\", ", "");
        assert!(parse_skin(&missing).is_err(), "missing palette fields are rejected");
    }

    #[test]
    fn preview_state_and_animator_frame_fixtures() {
        use crate::preview::{render_preview_with, PreviewOptions, PreviewState};

        let source = r##"{
          "formatVersion": 1, "id": "fixture-skin", "name": "Fixture",
          "size": { "width": 160, "height": 90 },
          "theme": { "colors": { "bg": "#101010", "text": "#ffffff" }, "fonts": {} },
          "resources": {
            "strip": { "src": "assets/strip.svg" },
            "play": { "src": "assets/play.svg" },
            "pause": { "src": "assets/pause.svg" }
          },
          "elements": [
            { "type": "Image", "id": "bg", "rect": [0, 0, 160, 90], "color": "bg" },
            { "type": "Animator", "id": "anim", "rect": [10, 10, 20, 20], "resource": "strip", "frames": 4, "fps": 8 },
            { "type": "Text", "id": "status", "rect": [10, 40, 140, 16], "bind": "player.status",
              "style": { "color": "text" } },
            { "type": "Button", "id": "play", "rect": [120, 60, 24, 24], "resource": "play",
              "alternate": { "when": "player.playing", "resource": "pause" }, "action": "player.togglePlay" }
          ]
        }"##;
        let skin = validate_skin(source, None).expect("fixture skin should validate");
        let mut assets = std::collections::BTreeMap::new();
        assets.insert(
            "assets/strip.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="20"><rect x="0" width="20" height="20" fill="#ff0000"/><rect x="20" width="20" height="20" fill="#00ff00"/><rect x="40" width="20" height="20" fill="#0000ff"/><rect x="60" width="20" height="20" fill="#ffff00"/></svg>"##
                .to_vec(),
        );
        assets.insert(
            "assets/play.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##
                .to_vec(),
        );
        assets.insert(
            "assets/pause.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#00ff00"/></svg>"##
                .to_vec(),
        );
        let pixel = |png: &[u8], x: u32, y: u32| -> [u8; 4] {
            let pixmap = resvg::tiny_skia::Pixmap::decode_png(png).expect("decode preview PNG");
            let offset = ((y * pixmap.width() + x) * 4) as usize;
            let data = pixmap.data();
            [data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]
        };
        let render = |state: PreviewState, frame: usize| {
            render_preview_with(
                &skin,
                &assets,
                1.0,
                PreviewOptions {
                    state,
                    frame,
                    fixture: None,
                },
            )
            .expect("render fixture preview")
        };

        // Playing + frame 0: animator shows the first (red) strip frame and the
        // button uses the alternate icon (green) while `player.playing` is true.
        let playing = render(PreviewState::Playing, 0);
        assert_eq!(pixel(&playing, 20, 20), [255, 0, 0, 255], "animator frame 0");
        assert_eq!(pixel(&playing, 132, 72), [0, 255, 0, 255], "playing alternate icon");

        // Frame selection shifts the sprite strip; the index wraps modulo frames.
        let frame2 = render(PreviewState::Playing, 2);
        assert_eq!(pixel(&frame2, 20, 20), [0, 0, 255, 255], "animator frame 2");
        let frame5 = render(PreviewState::Playing, 5);
        assert_eq!(pixel(&frame5, 20, 20), [0, 255, 0, 255], "frame 5 % 4 == 1");

        // Paused: base (red) icon, different image from playing.
        let paused = render(PreviewState::Paused, 0);
        assert_eq!(pixel(&paused, 132, 72), [255, 0, 0, 255], "paused base icon");
        assert_eq!(pixel(&paused, 20, 20), [255, 0, 0, 255], "animator still frame 0");
        assert_ne!(playing, paused, "status bindings change the render");

        // Stopped: base icon too, but status text and bound values differ from paused.
        let stopped = render(PreviewState::Stopped, 0);
        assert_eq!(pixel(&stopped, 132, 72), [255, 0, 0, 255]);
        assert_ne!(paused, stopped, "stopped fixture differs from paused");

        assert_eq!(PreviewState::parse("Paused"), Some(PreviewState::Paused));
        assert_eq!(PreviewState::parse("stop"), Some(PreviewState::Stopped));
        assert_eq!(PreviewState::parse("nope"), None);
        assert_eq!(PreviewState::Playing.as_str(), "playing");
    }

    #[test]
    fn preview_renders_nested_containers() {
        let mut skin = validate_skin(ANCHOR_SKIN, None).expect("anchor skin");
        let mut assets = std::collections::BTreeMap::new();
        assets.insert(
            "assets/dot.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ffa42b"/></svg>"##.to_vec(),
        );
        let png = preview::render_preview(&skin, &assets, 1.0).expect("render nested preview");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 400);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 240);

        // Preview at another target size re-flows anchors (as `skin preview --size` does).
        layout::resize_skin(&mut skin, 520.0, 300.0);
        let wide = preview::render_preview(&skin, &assets, 1.0).expect("render resized preview");
        assert_eq!(&wide[..4], &[0x89, b'P', b'N', b'G']);
        assert_eq!(u32::from_be_bytes([wide[16], wide[17], wide[18], wide[19]]), 520);
        assert_eq!(u32::from_be_bytes([wide[20], wide[21], wide[22], wide[23]]), 300);
        assert_ne!(wide, png, "resized preview should differ from the original");
        assert!(wide.len() > 200, "resized preview PNG unexpectedly small: {}", wide.len());
    }
}
