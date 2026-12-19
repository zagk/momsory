//! momsory skin format v1 (JSON).
//!
//! Design goals: explicit, typed, AI-friendly JSON; no scripts; colors/fonts are
//! referenced through theme tokens; layout is a tree of absolutely positioned
//! widgets (containers hold children in their local coordinates; array order =
//! z-order).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;

fn is_none<T>(value: &Option<T>) -> bool {
    value.is_none()
}

fn is_true(value: &bool) -> bool {
    *value
}

fn default_true() -> bool {
    true
}

/// App chrome theme presets a skin can request with `chrome` (in addition to
/// omitting the field, which is the same as `"default"`).
pub const CHROME_PRESETS: &[&str] = &["default", "odyssey"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Skin {
    /// Optional `$schema` hint (kept as-is by fmt).
    #[serde(rename = "$schema", default, skip_serializing_if = "is_none")]
    pub schema: Option<String>,
    pub format_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub description: Option<String>,
    pub size: Size,
    /// When true (the default) the app stretches the skin root width to the
    /// available stage width (never below `size.width`) while keeping
    /// `size.height`, re-flowing top-level elements by their anchors. Set to
    /// false for a fixed-size skin. Omitted when true.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub responsive: bool,
    /// Optional non-rectangular window shape. When present the whole app
    /// window is masked/clipped visually and the native window region is
    /// shaped to match (transparent outside areas ignore pointer input).
    #[serde(default, skip_serializing_if = "is_none")]
    pub shape: Option<SkinShape>,
    /// Optional app chrome theme preset (see [`CHROME_PRESETS`]). `None`
    /// with no `chromePalette` auto-derives the surrounding UI palette from
    /// `theme.colors`; `"default"` keeps the plain dark Modern chrome.
    #[serde(default, skip_serializing_if = "is_none")]
    pub chrome: Option<String>,
    /// Optional custom colors for the surrounding app UI (library, playlist,
    /// dialogs, menus); overrides `chrome` and auto-derivation when present.
    #[serde(default, skip_serializing_if = "is_none")]
    pub chrome_palette: Option<ChromePalette>,
    pub theme: Theme,
    #[serde(default)]
    pub resources: BTreeMap<String, Resource>,
    pub elements: Vec<Element>,
}

/// Non-rectangular window silhouette. Geometry is normalized so the same skin
/// shape scales with any window size; `roundedRect.radius` is in CSS pixels.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum SkinShape {
    /// Full-window ellipse.
    Ellipse,
    /// Full-window rectangle with rounded corners.
    RoundedRect { radius: f32 },
    /// Arbitrary polygon; points are normalized `[x, y]` in `0..=1`.
    Polygon { points: Vec<[f32; 2]> },
    /// Alpha mask image stretched to the window (theme resource key).
    Mask { resource: String },
}

/// Custom app-chrome palette: the colors of the UI surrounding the player
/// panel. Edited in the Skin Maker after auto-deriving from the skin colors.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChromePalette {
    pub panel: String,
    pub panel_alt: String,
    pub text: String,
    pub muted: String,
    pub border: String,
    pub control: String,
    pub on_control: String,
    pub accent: String,
    pub accent_alt: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Theme {
    /// Token name -> CSS color (#rgb, #rrggbb, #rrggbbaa, rgb(), rgba()).
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
    /// Token name -> CSS font shorthand (e.g. "700 22px 'Segoe UI', sans-serif").
    #[serde(default)]
    pub fonts: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Resource {
    /// Path relative to the skin directory (e.g. "assets/bg.svg").
    pub src: String,
}

/// A widget placed at `rect = [x, y, width, height]` in its parent's pixels
/// (the skin root for top-level elements, the container's top-left for children).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum Element {
    Image(ImageElement),
    Text(TextElement),
    Button(ButtonElement),
    /// Generic value slider (`bind` numeric binding, `action` receives value).
    Slider(SliderElement),
    /// Seek-position slider; same fields as Slider, action must be `player.seek`.
    SeekBar(SliderElement),
    /// Rotary knob; same fields/style as Slider (drag vertically / wheel / arrows).
    Knob(SliderElement),
    CoverArt(CoverArtElement),
    Spectrum(SpectrumElement),
    /// Segmented LED VU meter driven by stereo audio levels.
    VuMeter(VuMeterElement),
    /// Frame-by-frame animation from a horizontal sprite strip resource.
    Animator(AnimatorElement),
    /// Layout group: children use coordinates relative to this container's rect.
    Container(ContainerElement),
}

impl Element {
    pub fn id(&self) -> &str {
        match self {
            Element::Image(item) => &item.id,
            Element::Text(item) => &item.id,
            Element::Button(item) => &item.id,
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => &item.id,
            Element::CoverArt(item) => &item.id,
            Element::Spectrum(item) => &item.id,
            Element::VuMeter(item) => &item.id,
            Element::Animator(item) => &item.id,
            Element::Container(item) => &item.id,
        }
    }

    pub fn rect(&self) -> [f32; 4] {
        match self {
            Element::Image(item) => item.rect,
            Element::Text(item) => item.rect,
            Element::Button(item) => item.rect,
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => item.rect,
            Element::CoverArt(item) => item.rect,
            Element::Spectrum(item) => item.rect,
            Element::VuMeter(item) => item.rect,
            Element::Animator(item) => item.rect,
            Element::Container(item) => item.rect,
        }
    }

    pub fn set_rect(&mut self, rect: [f32; 4]) {
        match self {
            Element::Image(item) => item.rect = rect,
            Element::Text(item) => item.rect = rect,
            Element::Button(item) => item.rect = rect,
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => item.rect = rect,
            Element::CoverArt(item) => item.rect = rect,
            Element::Spectrum(item) => item.rect = rect,
            Element::VuMeter(item) => item.rect = rect,
            Element::Animator(item) => item.rect = rect,
            Element::Container(item) => item.rect = rect,
        }
    }

    pub fn anchor(&self) -> &Anchor {
        match self {
            Element::Image(item) => &item.anchor,
            Element::Text(item) => &item.anchor,
            Element::Button(item) => &item.anchor,
            Element::Slider(item) | Element::SeekBar(item) | Element::Knob(item) => &item.anchor,
            Element::CoverArt(item) => &item.anchor,
            Element::Spectrum(item) => &item.anchor,
            Element::VuMeter(item) => &item.anchor,
            Element::Animator(item) => &item.anchor,
            Element::Container(item) => &item.anchor,
        }
    }

    /// Child elements for containers, `None` for leaf widgets.
    pub fn children(&self) -> Option<&[Element]> {
        match self {
            Element::Container(item) => Some(&item.children),
            _ => None,
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Element>> {
        match self {
            Element::Container(item) => Some(&mut item.children),
            _ => None,
        }
    }
}

/// Edge of the parent that a child element can be pinned to.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AnchorEdge {
    Left,
    Top,
    Right,
    Bottom,
}

/// Parent edges an element is anchored to. Default: `["left", "top"]`.
///
/// When the parent is resized, each axis adapts by these rules:
/// - only `left` (or `top`): position and size stay fixed;
/// - only `right` (or `bottom`): keeps its distance to that edge (moves);
/// - both `left`+`right` (or `top`+`bottom`): stretches / shrinks;
/// - neither: stays centered on that axis (`[]` centers on both axes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Anchor(pub Vec<AnchorEdge>);

impl Default for Anchor {
    fn default() -> Self {
        Self(vec![AnchorEdge::Left, AnchorEdge::Top])
    }
}

impl Anchor {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn has(&self, edge: AnchorEdge) -> bool {
        self.0.contains(&edge)
    }

    pub fn left(&self) -> bool {
        self.has(AnchorEdge::Left)
    }

    pub fn right(&self) -> bool {
        self.has(AnchorEdge::Right)
    }

    pub fn top(&self) -> bool {
        self.has(AnchorEdge::Top)
    }

    pub fn bottom(&self) -> bool {
        self.has(AnchorEdge::Bottom)
    }
}

/// Layout group. Children are placed at `rect = [x, y, w, h]` relative to this
/// container's top-left corner; nested containers are allowed (max depth 8).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Clip children to the container bounds (default true).
    #[serde(default, skip_serializing_if = "is_none")]
    pub clip: Option<bool>,
    /// Clip corner radius in pixels (`clip` default true applies it).
    #[serde(default, skip_serializing_if = "is_none")]
    pub radius: Option<f32>,
    /// Children in z-order (later children draw on top).
    pub children: Vec<Element>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    #[serde(default, skip_serializing_if = "is_none")]
    pub resource: Option<String>,
    /// Theme color token used as a flat fill when `resource` is absent.
    #[serde(default, skip_serializing_if = "is_none")]
    pub color: Option<String>,
    /// Flat-fill color token while playback status is `playing` (optional).
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_playing: Option<String>,
    /// Flat-fill color token while playback status is `paused` (optional).
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_paused: Option<String>,
    /// Optional boolean binding; the image is hidden while it evaluates to false.
    #[serde(default, skip_serializing_if = "is_none")]
    pub visible_when: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub radius: Option<f32>,
    /// Optional 9-slice insets `[left, top, right, bottom]` in source pixels.
    /// Edges keep their pixel size while the center stretches to the rect.
    #[serde(default, skip_serializing_if = "is_none")]
    pub inset: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Text binding, e.g. `track.title`, `player.positionText`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub bind: Option<String>,
    /// Static text (used when `bind` is absent).
    #[serde(default, skip_serializing_if = "is_none")]
    pub text: Option<String>,
    /// Shown when a binding yields an empty string (e.g. no current track).
    #[serde(default, skip_serializing_if = "is_none")]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub style: Option<TextStyle>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextStyle {
    /// Theme font token.
    #[serde(default, skip_serializing_if = "is_none")]
    pub font: Option<String>,
    /// Theme color token.
    #[serde(default, skip_serializing_if = "is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub align: Option<TextAlign>,
    /// CSS letter-spacing value, e.g. "0.12em".
    #[serde(default, skip_serializing_if = "is_none")]
    pub letter_spacing: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub uppercase: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub opacity: Option<f32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ButtonElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Default resource key.
    pub resource: String,
    /// Action run on click (see catalog `actions`, kind "button").
    pub action: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub hover_resource: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub pressed_resource: Option<String>,
    /// Resource shown while the button is disabled (instead of dimming).
    #[serde(default, skip_serializing_if = "is_none")]
    pub disabled_resource: Option<String>,
    /// Resource override while a boolean binding is true (e.g. play -> pause).
    #[serde(default, skip_serializing_if = "is_none")]
    pub alternate: Option<Alternate>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tooltip: Option<String>,
    /// Boolean binding: button disabled while true.
    #[serde(default, skip_serializing_if = "is_none")]
    pub disabled_when: Option<String>,
    /// Boolean binding: highlight while true.
    #[serde(default, skip_serializing_if = "is_none")]
    pub active_when: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Alternate {
    /// Boolean binding.
    pub when: String,
    pub resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SliderElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Numeric binding for the current value (e.g. `player.positionMs`).
    pub bind: String,
    /// Optional numeric binding for the maximum (default: 1).
    #[serde(default, skip_serializing_if = "is_none")]
    pub max_bind: Option<String>,
    /// Value action: `player.seek` (ms) or `player.setVolume` (0..1).
    pub action: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub style: Option<SliderStyle>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SliderStyle {
    /// Theme color token.
    #[serde(default, skip_serializing_if = "is_none")]
    pub track_color: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fill_color: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub thumb_color: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub thumb_size: Option<f32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub track_height: Option<f32>,
    /// Resource key: slider track image (overrides vector track) or knob dial backdrop.
    #[serde(default, skip_serializing_if = "is_none")]
    pub track_resource: Option<String>,
    /// Resource key: slider fill image clipped to the current value.
    #[serde(default, skip_serializing_if = "is_none")]
    pub fill_resource: Option<String>,
    /// Resource key: slider thumb image (size = thumbSize or slider rect height).
    #[serde(default, skip_serializing_if = "is_none")]
    pub thumb_resource: Option<String>,
    /// Resource key: knob center cap image (replaces the vector cap circle).
    #[serde(default, skip_serializing_if = "is_none")]
    pub cap_resource: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CoverPlaceholder {
    /// Generic rounded square with a music note (default CoverArt fallback).
    Note,
    /// Spinning vinyl disc with an "M" label, matching the Modern Now Playing art.
    Vinyl,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoverArtElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    #[serde(default, skip_serializing_if = "is_none")]
    pub radius: Option<f32>,
    /// Artwork placeholder style when the track has no cover image.
    #[serde(default, skip_serializing_if = "is_none")]
    pub placeholder: Option<CoverPlaceholder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpectrumElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Number of bars (8..=64, default 24).
    #[serde(default, skip_serializing_if = "is_none")]
    pub bars: Option<u32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub style: Option<SpectrumStyle>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpectrumStyle {
    /// Theme color token.
    #[serde(default, skip_serializing_if = "is_none")]
    pub low_color: Option<String>,
    /// Theme color token.
    #[serde(default, skip_serializing_if = "is_none")]
    pub high_color: Option<String>,
    /// Gap between bars in pixels (default 2).
    #[serde(default, skip_serializing_if = "is_none")]
    pub gap: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VuMeterElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Number of LED segments per channel (4..=32, default 12).
    #[serde(default, skip_serializing_if = "is_none")]
    pub segments: Option<u32>,
    /// `mono` (one bar) or `stereo` (left + right, default).
    #[serde(default, skip_serializing_if = "is_none")]
    pub channels: Option<MeterChannels>,
    /// `horizontal` rows fill left-to-right (default) or `vertical` columns fill bottom-to-top.
    #[serde(default, skip_serializing_if = "is_none")]
    pub orientation: Option<MeterOrientation>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub style: Option<VuMeterStyle>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MeterChannels {
    Mono,
    #[default]
    Stereo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MeterOrientation {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VuMeterStyle {
    /// Theme color token for low-level segments.
    #[serde(default, skip_serializing_if = "is_none")]
    pub low_color: Option<String>,
    /// Theme color token for mid-level segments.
    #[serde(default, skip_serializing_if = "is_none")]
    pub mid_color: Option<String>,
    /// Theme color token for high-level/peak segments.
    #[serde(default, skip_serializing_if = "is_none")]
    pub high_color: Option<String>,
    /// Theme color token for unlit segments (defaults to translucent white).
    #[serde(default, skip_serializing_if = "is_none")]
    pub off_color: Option<String>,
    /// Theme color token for the peak-hold segment (defaults to highColor).
    #[serde(default, skip_serializing_if = "is_none")]
    pub peak_color: Option<String>,
    /// Gap between segments in pixels (default 2).
    #[serde(default, skip_serializing_if = "is_none")]
    pub gap: Option<f32>,
    /// Hold the loudest segment briefly before it decays (default true).
    #[serde(default, skip_serializing_if = "is_none")]
    pub peak_hold: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatorElement {
    pub id: String,
    pub rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Anchor::is_default")]
    pub anchor: Anchor,
    /// Resource key of a horizontal sprite strip (frames laid out left to right).
    pub resource: String,
    /// Number of frames in the strip (2..=64).
    pub frames: u32,
    /// Frames per second (1..=60, default 12).
    #[serde(default, skip_serializing_if = "is_none")]
    pub fps: Option<f32>,
    /// Loop the animation (default true). JSON key: "loop".
    #[serde(rename = "loop", default, skip_serializing_if = "is_none")]
    pub loop_animation: Option<bool>,
    /// Boolean binding: animate only while true (frame 0 is shown otherwise).
    #[serde(default, skip_serializing_if = "is_none")]
    pub play_when: Option<String>,
}
