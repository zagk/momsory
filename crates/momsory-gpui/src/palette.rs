//! Glint-style theme library.
//!
//! Themes are small code-free JSON files. Built-in themes are embedded from
//! `themes/*.json`; users can drop more `.json` files into
//! `<config dir>/themes/` and reload them from the Theme Gallery. A theme only
//! needs a few colors (`bg`, `panel`, `text`, `accent`): the rest are derived
//! and mixed automatically, like Glint's theme files.

use std::fs;
use std::path::Path;

use gpui_kit::component::Theme;
use gpui_kit::{App, Hsla, rgb};
use serde::Deserialize;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub author: &'static str,
    pub about: &'static str,
    pub tags: &'static [&'static str],
    pub mode: &'static str,
    /// Resolved UI font family (first available entry of `font_ui_stack`;
    /// empty = built-in default). [`resolve_palette_fonts`] fills this in.
    pub font_ui: &'static str,
    /// Resolved monospace font family (first available entry of
    /// `font_mono_stack`; defaults to [`DEFAULT_FONT_MONO`]).
    pub font_mono: &'static str,
    /// Requested UI font stack from `fonts.ui` (first = preferred family;
    /// empty = built-in default). Kept for export even when a later entry is
    /// the one that resolves on this machine.
    pub font_ui_stack: &'static [&'static str],
    /// Requested monospace font stack from `fonts.mono` (empty = default).
    pub font_mono_stack: &'static [&'static str],
    pub bg: u32,
    pub panel: u32,
    pub panel_alt: u32,
    pub border: u32,
    pub border_soft: u32,
    pub text: u32,
    pub muted: u32,
    pub dim: u32,
    pub accent: u32,
    pub accent_alt: u32,
    pub control: u32,
    pub on_control: u32,
    pub cover_bg: u32,
    pub glow: u32,
    /// Corner-radius multiplier from `style.corners` (`0.0` square, `0.55`
    /// soft, `1.0` default, `1.45` round).
    pub corner_scale: f32,
    /// Alternating list-row stripes (`style.stripes`).
    pub stripes: bool,
    /// Spacing multiplier from `style.density` (0.85 compact, 1.0 default).
    pub density: f32,
    /// Outer content margin in px from `style.margin` (0–32, default 14).
    /// `0` is grid mode: content panels sit flush against the sidebar and
    /// window edges with no inner gap and square corners.
    pub margin: f32,
    /// Typography multiplier from `style.textScale` (0.85–1.2, default 1.0).
    pub text_scale: f32,
    /// Per-role typography multipliers from `style.typeRoles`
    /// (`heading` / `body` / `caption`, each 0.8–1.3, default 1.0).
    pub type_roles: TypeRoles,
    /// Per-widget typography multipliers from `style.widgetScales`
    /// (`sidebar` / `playlist` / `player` / `pages`, each 0.8–1.3, default 1.0).
    pub widget_scales: WidgetScales,
    /// Motion style from `style.motion` (`full` animates view switches and
    /// notices; `reduced` renders them immediately).
    pub motion: Motion,
    /// Window backdrop style from `style.backdrop` (`solid` or `gradient`).
    pub backdrop: Backdrop,
    /// Bottom-right gradient end color when `backdrop` is `Gradient` (equals
    /// `bg` for solid).
    pub backdrop_end: u32,
}

/// Motion style from the theme's `style.motion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// Fade/slide view switches and notices (default).
    Full,
    /// Render view switches and notices immediately without animation.
    Reduced,
}

/// Window backdrop style from the theme's `style.backdrop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Plain `bg` (default).
    Solid,
    /// 135° gradient from `bg` to `backdrop_end` (20% accent tint of `bg`).
    Gradient,
}

/// Bounds and default for the theme `style.textScale` typography multiplier.
pub const MIN_TEXT_SCALE: f32 = 0.85;
pub const MAX_TEXT_SCALE: f32 = 1.2;
pub const DEFAULT_TEXT_SCALE: f32 = 1.0;

/// Bounds and default for the theme `style.margin` content margin (px).
/// `0` switches the layout to grid mode: no outer margin or panel gap and
/// square corners (`Palette::corner_radius` returns 0).
pub const MIN_THEME_MARGIN: f32 = 0.0;
pub const MAX_THEME_MARGIN: f32 = 32.0;
pub const DEFAULT_THEME_MARGIN: f32 = 14.0;

/// Base-size thresholds used to assign a `.text_size(...)` call site to one
/// of the `style.typeRoles` multipliers: `base >= 13.5` is a heading,
/// `base <= 10.5` is a caption, anything in between is body text.
pub const ROLE_HEADING_MIN_BASE: f32 = 13.5;
pub const ROLE_CAPTION_MAX_BASE: f32 = 10.5;
/// Bounds for each `style.typeRoles` multiplier.
pub const MIN_ROLE_SCALE: f32 = 0.8;
pub const MAX_ROLE_SCALE: f32 = 1.3;

/// Per-role typography multipliers from `style.typeRoles` (all default 1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeRoles {
    pub heading: f32,
    pub body: f32,
    pub caption: f32,
}

impl Default for TypeRoles {
    fn default() -> Self {
        Self {
            heading: 1.0,
            body: 1.0,
            caption: 1.0,
        }
    }
}

impl TypeRoles {
    /// True when every role multiplier is the default 1.0.
    pub fn is_default(&self) -> bool {
        (self.heading - 1.0).abs() <= 0.0005
            && (self.body - 1.0).abs() <= 0.0005
            && (self.caption - 1.0).abs() <= 0.0005
    }
}

/// Bounds for each `style.widgetScales` multiplier.
pub const MIN_WIDGET_SCALE: f32 = 0.8;
pub const MAX_WIDGET_SCALE: f32 = 1.3;

/// Top-level app areas whose text can be scaled independently through
/// `style.widgetScales`. Chrome outside these areas (title bar, floating
/// menus, modal dialogs, toasts, drag overlays) follows `textScale` ×
/// `typeRoles` only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    /// Library sidebar: header, search, nav items, folder rows, track rows,
    /// grid/thumbnail views and sidebar plugin-page entries.
    Sidebar,
    /// Playlist / queue pane: header, search, folder cards, rows and views.
    Playlist,
    /// Player stage: now-playing card, transport labels, EQ panel and
    /// skin-rendered elements.
    Player,
    /// Non-player main views: Theme Gallery, Plugin Market, plugin pages,
    /// Skin Maker and the Options overlay.
    Pages,
}

/// Per-widget typography multipliers from `style.widgetScales` (all 1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetScales {
    pub sidebar: f32,
    pub playlist: f32,
    pub player: f32,
    pub pages: f32,
}

impl Default for WidgetScales {
    fn default() -> Self {
        Self {
            sidebar: 1.0,
            playlist: 1.0,
            player: 1.0,
            pages: 1.0,
        }
    }
}

impl WidgetScales {
    /// True when every widget multiplier is the default 1.0.
    pub fn is_default(&self) -> bool {
        (self.sidebar - 1.0).abs() <= 0.0005
            && (self.playlist - 1.0).abs() <= 0.0005
            && (self.player - 1.0).abs() <= 0.0005
            && (self.pages - 1.0).abs() <= 0.0005
    }

    /// Multiplier for `widget`.
    pub fn get(&self, widget: Widget) -> f32 {
        match widget {
            Widget::Sidebar => self.sidebar,
            Widget::Playlist => self.playlist,
            Widget::Player => self.player,
            Widget::Pages => self.pages,
        }
    }
}

impl Palette {
    /// Scales a base corner radius by the theme's `style.corners` factor.
    /// Grid mode (`style.margin` = 0) squares every corner so flush panels
    /// tile edge-to-edge.
    pub fn corner_radius(&self, base: f32) -> f32 {
        if self.margin <= 0.0005 {
            return 0.0;
        }
        (base * self.corner_scale).clamp(0.0, 4000.0)
    }

    /// Scales a base font size by `style.textScale` and the matching
    /// `style.typeRoles` multiplier (heading >= 13.5 base, caption <= 10.5
    /// base, body in between).
    pub fn font_size(&self, base: f32) -> f32 {
        let role = if base >= ROLE_HEADING_MIN_BASE {
            self.type_roles.heading
        } else if base <= ROLE_CAPTION_MAX_BASE {
            self.type_roles.caption
        } else {
            self.type_roles.body
        };
        (base * self.text_scale * role).clamp(1.0, 400.0)
    }

    /// Scales a base font size for text inside `widget`: `textScale`,
    /// the matching `typeRoles` band and the widget's `style.widgetScales`
    /// multiplier. Chrome (title bar, menus, dialogs, overlays) uses
    /// [`Palette::font_size`] directly.
    pub fn widget_font_size(&self, widget: Widget, base: f32) -> f32 {
        (self.font_size(base) * self.widget_scales.get(widget)).clamp(1.0, 400.0)
    }

    /// Scales a base padding/gap by the theme's `style.density` factor
    /// (`compact` = 0.85, default = 1.0).
    pub fn space(&self, base: f32) -> f32 {
        (base * self.density).clamp(0.0, 400.0)
    }
}

const BUILTIN_THEMES: &[(&str, &str)] = &[
    (
        "midnight-studio",
        include_str!("../themes/midnight-studio.json"),
    ),
    (
        "odyssey-paper",
        include_str!("../themes/odyssey-paper.json"),
    ),
    ("matcha-grove", include_str!("../themes/matcha-grove.json")),
    ("neon-harbor", include_str!("../themes/neon-harbor.json")),
    ("ember-slate", include_str!("../themes/ember-slate.json")),
];

pub struct ThemeLibrary {
    pub themes: Vec<Palette>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    #[serde(default)]
    momsory: String,
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    about: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    fonts: ThemeFontsFile,
    #[serde(default)]
    colors: ThemeColorsFile,
    #[serde(default)]
    style: ThemeStyleFile,
}

/// Optional theme-level style choices: `corners` (`default`/`square`/`soft`/
/// `round`), `stripes` (alternating list-row backgrounds), `density`
/// (`default`/`compact`), `textScale` (typography multiplier 0.85–1.2,
/// default 1.0), `typeRoles` (`heading`/`body`/`caption` multipliers
/// 0.8–1.3, default 1.0), `widgetScales` (`sidebar`/`playlist`/`player`/
/// `pages` multipliers 0.8–1.3, default 1.0), `margin` (content outer margin
/// 0–32 px, default 14; 0 = grid mode), `motion` (`full`/`reduced`) and
/// `backdrop` (`solid`/`gradient`).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeStyleFile {
    #[serde(default)]
    corners: Option<String>,
    #[serde(default)]
    stripes: Option<bool>,
    #[serde(default)]
    density: Option<String>,
    #[serde(default)]
    margin: Option<f64>,
    #[serde(default, rename = "textScale")]
    text_scale: Option<f64>,
    #[serde(default, rename = "typeRoles")]
    type_roles: Option<ThemeTypeRolesFile>,
    #[serde(default, rename = "widgetScales")]
    widget_scales: Option<ThemeWidgetScalesFile>,
    #[serde(default)]
    motion: Option<String>,
    #[serde(default)]
    backdrop: Option<String>,
}

/// Optional per-widget typography multipliers under `style.widgetScales`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeWidgetScalesFile {
    #[serde(default)]
    sidebar: Option<f64>,
    #[serde(default)]
    playlist: Option<f64>,
    #[serde(default)]
    player: Option<f64>,
    #[serde(default)]
    pages: Option<f64>,
}

/// Optional per-role typography multipliers under `style.typeRoles`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeTypeRolesFile {
    #[serde(default)]
    heading: Option<f64>,
    #[serde(default)]
    body: Option<f64>,
    #[serde(default)]
    caption: Option<f64>,
}

/// Optional font tokens: `{ "ui": "Inter", "mono": "JetBrains Mono" }`, or a
/// fallback stack such as `"ui": ["Inter", "Segoe UI", "Malgun Gothic"]`
/// (1–4 families, first one available on this machine wins).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFontsFile {
    #[serde(default)]
    ui: Option<serde_json::Value>,
    #[serde(default)]
    mono: Option<serde_json::Value>,
}

/// Default monospace family used by the prototype chrome.
pub const DEFAULT_FONT_MONO: &str = "Cascadia Mono";
/// Empty `font_ui` means "use the gpui-kit / OS default UI font".
pub const DEFAULT_FONT_UI: &str = "";
/// Maximum number of families in one `fonts.ui` / `fonts.mono` stack.
pub const MAX_FONT_STACK: usize = 4;
/// Family name that cannot exist, used to probe what the text system returns
/// for a missing font.
pub const MISSING_FONT_PROBE: &str = "momsory-font-probe-not-installed";
/// Largest `theme.json` accepted from a theme bundle folder.
pub const MAX_THEME_FILE_BYTES: u64 = 64 * 1024;

/// Parses `fonts.ui` / `fonts.mono`: either one family name or an array of
/// 1–`MAX_FONT_STACK` names (trimmed, deduplicated, order preserved).
fn parse_font_stack(
    value: &Option<serde_json::Value>,
    field: &str,
) -> Result<Vec<&'static str>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let raw: Vec<&str> = match value {
        serde_json::Value::String(name) => vec![name.as_str()],
        serde_json::Value::Array(items) => {
            if items.is_empty() || items.len() > MAX_FONT_STACK {
                return Err(format!(
                    "`{field}` must list 1-{MAX_FONT_STACK} font families (omit the field to use the default)"
                ));
            }
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                let Some(name) = item.as_str() else {
                    return Err(format!(
                        "`{field}` must be a font family name or a list of family names (got {item})"
                    ));
                };
                names.push(name);
            }
            names
        }
        other => {
            return Err(format!(
                "`{field}` must be a font family name or a list of 1-{MAX_FONT_STACK} family names (got {other})"
            ));
        }
    };
    let mut stack: Vec<&'static str> = Vec::with_capacity(raw.len());
    for name in raw {
        let family = validate_font_family(name, field)?;
        if !stack.contains(&family) {
            stack.push(family);
        }
    }
    Ok(stack)
}

/// Validates one `fonts.ui` / `fonts.mono` family name (1–48 chars of letters,
/// digits, spaces, `-`, `_`, `.`; no leading/trailing `.` or `-`) and returns
/// it trimmed as a `'static` string.
fn validate_font_family(raw: &str, field: &str) -> Result<&'static str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "`{field}` must not be empty (omit the field to use the default)"
        ));
    }
    if trimmed.chars().count() > 48 {
        return Err(format!("`{field}` must be at most 48 characters"));
    }
    if trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.starts_with('-')
        || trimmed.ends_with('-')
    {
        return Err(format!("`{field}` must not start or end with '.' or '-'"));
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.'))
    {
        return Err(format!(
            "`{field}` may only contain letters, digits, spaces, '-', '_' and '.' (got '{trimmed}')"
        ));
    }
    Ok(leak(trimmed.to_string()))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThemeColorsFile {
    bg: Option<String>,
    panel: Option<String>,
    panel_alt: Option<String>,
    border: Option<String>,
    border_soft: Option<String>,
    text: Option<String>,
    muted: Option<String>,
    dim: Option<String>,
    accent: Option<String>,
    accent_alt: Option<String>,
    control: Option<String>,
    on_control: Option<String>,
    cover_bg: Option<String>,
    glow: Option<String>,
}

fn parse_hex(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    let hex = trimmed.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn channel(value: u32, shift: u32) -> f32 {
    ((value >> shift) & 0xff) as f32
}

/// Mixes `amount` of `other` into `base` for each RGB channel.
fn mix(base: u32, other: u32, amount: f32) -> u32 {
    let amount = amount.clamp(0.0, 1.0);
    let blend = |shift: u32| -> u32 {
        let mixed = channel(base, shift) + (channel(other, shift) - channel(base, shift)) * amount;
        (mixed.round().clamp(0.0, 255.0) as u32) << shift
    };
    blend(16) | blend(8) | blend(0)
}

fn leak(value: String) -> &'static str {
    Box::leak(value.into_boxed_str())
}

pub(crate) fn is_kebab_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

/// Strips a leading UTF-8 byte-order mark (Windows Notepad / PowerShell
/// `-Encoding UTF8` files often start with one); serde_json rejects a BOM as a
/// syntax error even though the JSON after it is valid.
pub(crate) fn strip_bom(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

fn parse_theme(source: &str, id_hint: &str) -> Result<Palette, String> {
    let file: ThemeFile =
        serde_json::from_str(strip_bom(source)).map_err(|error| error.to_string())?;
    if file.momsory != "theme" {
        return Err("`momsory` must be \"theme\"".to_string());
    }
    if file.version != Some(1) {
        return Err("`version` must be 1".to_string());
    }
    if !is_kebab_id(id_hint) {
        return Err(format!(
            "invalid theme id '{id_hint}' (file name must be lowercase letters, digits and single hyphens)"
        ));
    }
    let name = file.name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("`name` is required (up to 40 characters)".to_string());
    }
    if file.author.chars().count() > 40 {
        return Err("`author` must be at most 40 characters".to_string());
    }
    if file.about.chars().count() > 160 {
        return Err("`about` must be at most 160 characters".to_string());
    }
    if file.tags.len() > 5 {
        return Err("at most 5 `tags` are allowed".to_string());
    }
    for tag in &file.tags {
        // The link check is case-insensitive like Theme Studio's lowercased
        // tag filter, so "HTTP…" / "Http…" tags cannot slip through the host
        // and then silently vanish in the editor.
        if tag.is_empty()
            || tag.chars().count() > 16
            || tag.to_ascii_lowercase().starts_with("http")
        {
            return Err(format!("invalid tag '{tag}' (1-16 characters, no links)"));
        }
    }
    let mode = match file.mode.as_deref().unwrap_or("dark") {
        "dark" => "dark",
        "light" => "light",
        "system" => "system",
        other => {
            return Err(format!(
                "`mode` must be dark, light or system (got '{other}')"
            ));
        }
    };

    let corner_scale = match file.style.corners.as_deref().unwrap_or("default") {
        "default" => 1.0,
        "square" => 0.0,
        "soft" => 0.55,
        "round" => 1.45,
        other => {
            return Err(format!(
                "`style.corners` must be default, square, soft or round (got '{other}')"
            ));
        }
    };
    let stripes = file.style.stripes.unwrap_or(false);
    let density = match file.style.density.as_deref().unwrap_or("default") {
        "default" => 1.0,
        "compact" => 0.85,
        other => {
            return Err(format!(
                "`style.density` must be default or compact (got '{other}')"
            ));
        }
    };
    let margin = match file.style.margin {
        None => DEFAULT_THEME_MARGIN,
        Some(value) => {
            // f64 tolerance so the inclusive 0 / 32 bounds pass.
            let min = MIN_THEME_MARGIN as f64 - 1.0e-6;
            let max = MAX_THEME_MARGIN as f64 + 1.0e-6;
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(format!(
                    "`style.margin` must be a number from {MIN_THEME_MARGIN} to {MAX_THEME_MARGIN} (got {value})"
                ));
            }
            value as f32
        }
    };
    let backdrop = match file.style.backdrop.as_deref().unwrap_or("solid") {
        "solid" => Backdrop::Solid,
        "gradient" => Backdrop::Gradient,
        other => {
            return Err(format!(
                "`style.backdrop` must be solid or gradient (got '{other}')"
            ));
        }
    };
    let motion = match file.style.motion.as_deref().unwrap_or("full") {
        "full" => Motion::Full,
        "reduced" => Motion::Reduced,
        other => {
            return Err(format!(
                "`style.motion` must be full or reduced (got '{other}')"
            ));
        }
    };
    let text_scale = match file.style.text_scale {
        None => DEFAULT_TEXT_SCALE,
        Some(value) => {
            // Compare in f64 with a tolerance: `0.85_f32 as f64` is slightly
            // above 0.85, which would otherwise reject the inclusive bound.
            let min = MIN_TEXT_SCALE as f64 - 1.0e-6;
            let max = MAX_TEXT_SCALE as f64 + 1.0e-6;
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(format!(
                    "`style.textScale` must be a number from {MIN_TEXT_SCALE} to {MAX_TEXT_SCALE} (got {value})"
                ));
            }
            value as f32
        }
    };
    let role_scale = |value: Option<f64>, name: &str| -> Result<f32, String> {
        let Some(value) = value else {
            return Ok(1.0);
        };
        // f64 tolerance like textScale so the inclusive 0.8 / 1.3 bounds pass.
        let min = MIN_ROLE_SCALE as f64 - 1.0e-6;
        let max = MAX_ROLE_SCALE as f64 + 1.0e-6;
        if !value.is_finite() || !(min..=max).contains(&value) {
            return Err(format!(
                "`style.typeRoles.{name}` must be a number from {MIN_ROLE_SCALE} to {MAX_ROLE_SCALE} (got {value})"
            ));
        }
        Ok(value as f32)
    };
    let type_roles = match file.style.type_roles.as_ref() {
        Some(roles) => TypeRoles {
            heading: role_scale(roles.heading, "heading")?,
            body: role_scale(roles.body, "body")?,
            caption: role_scale(roles.caption, "caption")?,
        },
        None => TypeRoles::default(),
    };
    let widget_scale = |value: Option<f64>, name: &str| -> Result<f32, String> {
        let Some(value) = value else {
            return Ok(1.0);
        };
        // f64 tolerance like textScale so the inclusive 0.8 / 1.3 bounds pass.
        let min = MIN_WIDGET_SCALE as f64 - 1.0e-6;
        let max = MAX_WIDGET_SCALE as f64 + 1.0e-6;
        if !value.is_finite() || !(min..=max).contains(&value) {
            return Err(format!(
                "`style.widgetScales.{name}` must be a number from {MIN_WIDGET_SCALE} to {MAX_WIDGET_SCALE} (got {value})"
            ));
        }
        Ok(value as f32)
    };
    let widget_scales = match file.style.widget_scales.as_ref() {
        Some(scales) => WidgetScales {
            sidebar: widget_scale(scales.sidebar, "sidebar")?,
            playlist: widget_scale(scales.playlist, "playlist")?,
            player: widget_scale(scales.player, "player")?,
            pages: widget_scale(scales.pages, "pages")?,
        },
        None => WidgetScales::default(),
    };

    let colors = &file.colors;
    let required = |value: &Option<String>, name: &str| -> Result<u32, String> {
        let raw = value
            .as_deref()
            .ok_or_else(|| format!("`colors.{name}` is required"))?;
        parse_hex(raw).ok_or_else(|| format!("`colors.{name}` must be #rrggbb (got '{raw}')"))
    };
    let optional = |value: &Option<String>, name: &str| -> Result<Option<u32>, String> {
        match value.as_deref() {
            Some(raw) => parse_hex(raw)
                .map(Some)
                .ok_or_else(|| format!("`colors.{name}` must be #rrggbb (got '{raw}')")),
            None => Ok(None),
        }
    };
    let bg = required(&colors.bg, "bg")?;
    let panel = required(&colors.panel, "panel")?;
    let text = required(&colors.text, "text")?;
    let accent = required(&colors.accent, "accent")?;
    let panel_alt =
        optional(&colors.panel_alt, "panelAlt")?.unwrap_or_else(|| mix(panel, text, 0.07));
    let border = optional(&colors.border, "border")?.unwrap_or_else(|| mix(panel, text, 0.16));
    let border_soft =
        optional(&colors.border_soft, "borderSoft")?.unwrap_or_else(|| mix(panel, text, 0.09));
    let muted = optional(&colors.muted, "muted")?.unwrap_or_else(|| mix(text, panel, 0.36));
    let dim = optional(&colors.dim, "dim")?.unwrap_or_else(|| mix(text, panel, 0.56));
    let accent_alt =
        optional(&colors.accent_alt, "accentAlt")?.unwrap_or_else(|| mix(accent, panel, 0.10));
    let control = optional(&colors.control, "control")?.unwrap_or(panel_alt);
    let on_control = optional(&colors.on_control, "onControl")?.unwrap_or(text);
    let cover_bg = optional(&colors.cover_bg, "coverBg")?.unwrap_or_else(|| mix(panel, bg, 0.5));
    let glow = optional(&colors.glow, "glow")?.unwrap_or(accent);
    // The gradient backdrop fades from `bg` into a 20% accent tint of `bg`.
    let backdrop_end = match backdrop {
        Backdrop::Solid => bg,
        Backdrop::Gradient => mix(bg, accent, 0.20),
    };

    let tags: Vec<&'static str> = file.tags.iter().map(|tag| leak(tag.clone())).collect();
    let font_ui_stack = parse_font_stack(&file.fonts.ui, "fonts.ui")?;
    let font_mono_stack = parse_font_stack(&file.fonts.mono, "fonts.mono")?;
    // Until `resolve_palette_fonts` runs, the first requested family is the
    // primary one (built-in defaults when the stack is empty).
    let font_ui = font_ui_stack.first().copied().unwrap_or(DEFAULT_FONT_UI);
    let font_mono = font_mono_stack
        .first()
        .copied()
        .unwrap_or(DEFAULT_FONT_MONO);
    let font_ui_stack: &'static [&'static str] = Box::leak(font_ui_stack.into_boxed_slice());
    let font_mono_stack: &'static [&'static str] = Box::leak(font_mono_stack.into_boxed_slice());
    Ok(Palette {
        id: leak(id_hint.to_string()),
        name: leak(name.to_string()),
        author: leak(file.author.trim().to_string()),
        about: leak(file.about.trim().to_string()),
        tags: Box::leak(tags.into_boxed_slice()),
        mode,
        font_ui,
        font_mono,
        font_ui_stack,
        font_mono_stack,
        bg,
        panel,
        panel_alt,
        border,
        border_soft,
        text,
        muted,
        dim,
        accent,
        accent_alt,
        control,
        on_control,
        cover_bg,
        glow,
        corner_scale,
        stripes,
        density,
        margin,
        text_scale,
        type_roles,
        widget_scales,
        motion,
        backdrop,
        backdrop_end,
    })
}

/// Picks the first family of `stack` that `is_available` accepts (installed
/// system fonts and registered bundle fonts both count). `None` when the
/// stack is empty or nothing in it can be resolved.
pub fn resolve_font_stack(
    stack: &'static [&'static str],
    mut is_available: impl FnMut(&str) -> bool,
) -> Option<&'static str> {
    stack.iter().copied().find(|family| is_available(family))
}

/// Returns `palette` with `font_ui` / `font_mono` resolved to the first
/// available family of each requested stack, falling back to the built-in
/// defaults when no entry can be resolved. The stacks themselves are kept so
/// exported JSON still lists every requested family.
pub fn resolve_palette_fonts(
    palette: &Palette,
    mut is_available: impl FnMut(&str) -> bool,
) -> Palette {
    Palette {
        font_ui: resolve_font_stack(palette.font_ui_stack, &mut is_available)
            .unwrap_or(DEFAULT_FONT_UI),
        font_mono: resolve_font_stack(palette.font_mono_stack, &mut is_available)
            .unwrap_or(DEFAULT_FONT_MONO),
        ..*palette
    }
}

/// Loads the embedded themes followed by user themes from `user_dir`:
/// `<user_dir>/*.json` files and `<user_dir>/<id>/theme.json` bundle folders
/// (sorted; invalid files are reported as warnings and skipped). Bundled
/// fonts, when present, live in `<user_dir>/<id>/fonts/` (see
/// `font_bundles`). The first theme is the default.
pub fn load_themes(user_dir: Option<&Path>) -> ThemeLibrary {
    let mut library = ThemeLibrary {
        themes: Vec::new(),
        warnings: Vec::new(),
    };
    for (id, source) in BUILTIN_THEMES {
        match parse_theme(source, id) {
            Ok(theme) => library.themes.push(theme),
            Err(error) => library.warnings.push(format!("{id}.json: {error}")),
        }
    }
    if let Some(dir) = user_dir {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => return library,
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .collect();
        paths.sort();
        for path in paths {
            let label = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("theme.json")
                .to_string();
            let stem = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            if library.themes.iter().any(|theme| theme.id == stem) {
                library.warnings.push(format!(
                    "{label}: 테마 id '{stem}'가 이미 있습니다 — 건너뜀"
                ));
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(source) => match parse_theme(&source, &stem) {
                    Ok(theme) => library.themes.push(theme),
                    Err(error) => library.warnings.push(format!("{label}: {error}")),
                },
                Err(error) => library
                    .warnings
                    .push(format!("{label}: 파일을 읽을 수 없습니다 ({error})")),
            }
        }
        // Theme bundle folders: `<user_dir>/<id>/theme.json`. `<id>.json`
        // wins when both exist for the same id.
        let mut folders: Vec<_> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(is_kebab_id)
                    && path.join("theme.json").is_file()
            })
            .collect();
        folders.sort();
        for folder in folders {
            let id = folder
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            let label = format!("{id}/theme.json");
            if library.themes.iter().any(|theme| theme.id == id) {
                library
                    .warnings
                    .push(format!("{label}: 테마 id '{id}'가 이미 있습니다 — 건너뜀"));
                continue;
            }
            let path = folder.join("theme.json");
            match fs::metadata(&path) {
                Ok(metadata) if metadata.len() > MAX_THEME_FILE_BYTES => {
                    library.warnings.push(format!(
                        "{label}: 파일이 너무 큽니다 ({}바이트 > 최대 {MAX_THEME_FILE_BYTES}바이트)",
                        metadata.len()
                    ));
                    continue;
                }
                Err(error) => {
                    library
                        .warnings
                        .push(format!("{label}: 파일을 읽을 수 없습니다 ({error})"));
                    continue;
                }
                Ok(_) => {}
            }
            match fs::read_to_string(&path) {
                Ok(source) => match parse_theme(&source, &id) {
                    Ok(theme) => library.themes.push(theme),
                    Err(error) => library.warnings.push(format!("{label}: {error}")),
                },
                Err(error) => library
                    .warnings
                    .push(format!("{label}: 파일을 읽을 수 없습니다 ({error})")),
            }
        }
    }
    library
}

pub fn is_builtin_theme(id: &str) -> bool {
    BUILTIN_THEMES
        .iter()
        .any(|(builtin_id, _)| *builtin_id == id)
}

pub fn color_hex(value: u32) -> String {
    format!("#{:06x}", value & 0x00ff_ffff)
}

/// Relative luminance (WCAG) of an sRGB color.
pub fn relative_luminance(value: u32) -> f32 {
    let linear = |shift: u32| -> f32 {
        let c = channel(value, shift) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

/// WCAG contrast ratio between two colors (1.0 = identical, 21.0 = black/white).
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn fit_luminance(color: u32, toward: u32, max_lum: f32) -> u32 {
    if relative_luminance(color) <= max_lum {
        return color;
    }
    let mut low = 0.0f32;
    let mut high = 1.0f32;
    for _ in 0..14 {
        let mid = (low + high) * 0.5;
        if relative_luminance(blend_color(color, toward, mid)) > max_lum {
            low = mid;
        } else {
            high = mid;
        }
    }
    blend_color(color, toward, high)
}

fn lift_luminance(color: u32, toward: u32, min_lum: f32) -> u32 {
    if relative_luminance(color) >= min_lum {
        return color;
    }
    let mut low = 0.0f32;
    let mut high = 1.0f32;
    for _ in 0..14 {
        let mid = (low + high) * 0.5;
        if relative_luminance(blend_color(color, toward, mid)) < min_lum {
            low = mid;
        } else {
            high = mid;
        }
    }
    blend_color(color, toward, high)
}

/// Repairs a blended palette so mixing a dark theme with a light/hybrid theme
/// (or two very different themes) stays readable: surfaces keep the polarity
/// of the mixed background, and text/muted/dim keep enough contrast.
pub fn ensure_legible(p: &mut Palette) {
    if relative_luminance(p.bg) < 0.4 {
        let ink = 0xf2f4f7;
        p.panel = fit_luminance(p.panel, p.bg, 0.10);
        p.panel_alt = fit_luminance(p.panel_alt, p.bg, 0.14);
        p.control = fit_luminance(p.control, p.bg, 0.12);
        p.cover_bg = fit_luminance(p.cover_bg, p.bg, 0.10);
        p.border = fit_luminance(p.border, p.panel_alt, 0.20);
        p.border_soft = fit_luminance(p.border_soft, p.panel, 0.15);
        if contrast_ratio(p.text, p.panel) < 4.5 || contrast_ratio(p.text, p.bg) < 4.5 {
            p.text = blend_color(ink, p.text, 0.12);
        }
        if contrast_ratio(p.muted, p.panel) < 3.0 {
            p.muted = blend_color(p.text, p.panel, 0.35);
        }
        if contrast_ratio(p.dim, p.panel) < 2.2 {
            p.dim = blend_color(p.text, p.panel, 0.52);
        }
        if contrast_ratio(p.on_control, p.control) < 3.0 {
            p.on_control = blend_color(ink, p.on_control, 0.12);
        }
        if contrast_ratio(p.cover_bg, p.accent) < 3.0 {
            p.cover_bg = blend_color(0x101216, p.cover_bg, 0.2);
        }
        if contrast_ratio(p.accent, p.panel) < 3.0 {
            p.accent = lift_luminance(p.accent, 0xffffff, 0.35);
        }
        if contrast_ratio(p.accent_alt, p.panel) < 2.2 {
            p.accent_alt = lift_luminance(p.accent_alt, 0xffffff, 0.28);
        }
    } else {
        let ink = 0x14161b;
        p.panel = lift_luminance(p.panel, 0xffffff, 0.62);
        p.panel_alt = lift_luminance(p.panel_alt, 0xffffff, 0.72);
        p.control = lift_luminance(p.control, 0xffffff, 0.62);
        p.cover_bg = lift_luminance(p.cover_bg, 0xffffff, 0.55);
        p.border = lift_luminance(p.border, 0xffffff, 0.52);
        p.border_soft = lift_luminance(p.border_soft, 0xffffff, 0.60);
        if contrast_ratio(p.text, p.panel) < 4.5 || contrast_ratio(p.text, p.bg) < 4.5 {
            p.text = blend_color(ink, p.text, 0.12);
        }
        if contrast_ratio(p.muted, p.panel) < 3.0 {
            p.muted = blend_color(p.text, p.panel, 0.35);
        }
        if contrast_ratio(p.dim, p.panel) < 2.2 {
            p.dim = blend_color(p.text, p.panel, 0.52);
        }
        if contrast_ratio(p.on_control, p.control) < 3.0 {
            p.on_control = blend_color(ink, p.on_control, 0.12);
        }
        if contrast_ratio(p.cover_bg, p.accent) < 3.0 {
            p.cover_bg = lift_luminance(p.cover_bg, 0xffffff, 0.55);
        }
        if contrast_ratio(p.accent, p.panel) < 2.2 {
            p.accent = fit_luminance(p.accent, 0x000000, 0.16);
        }
    }
}

/// Repairs only the text ramp / accent contrast for part-mixed palettes:
/// surfaces stay exactly as chosen, ink polarity follows the panel luminance.
fn ensure_text_legible(p: &mut Palette) {
    if relative_luminance(p.panel) >= 0.45 {
        let ink = 0x14161b;
        if contrast_ratio(p.text, p.panel) < 4.5 {
            p.text = blend_color(ink, p.text, 0.12);
        }
        if contrast_ratio(p.muted, p.panel) < 3.0 {
            p.muted = blend_color(p.text, p.panel, 0.35);
        }
        if contrast_ratio(p.dim, p.panel) < 2.2 {
            p.dim = blend_color(p.text, p.panel, 0.52);
        }
        if contrast_ratio(p.on_control, p.control) < 3.0 {
            p.on_control = blend_color(ink, p.on_control, 0.12);
        }
        if contrast_ratio(p.accent, p.panel) < 2.2 {
            p.accent = fit_luminance(p.accent, 0x000000, 0.16);
        }
        if contrast_ratio(p.accent_alt, p.panel) < 2.2 {
            p.accent_alt = fit_luminance(p.accent_alt, 0x000000, 0.16);
        }
        if contrast_ratio(p.cover_bg, p.accent) < 3.0 {
            p.cover_bg = lift_luminance(p.cover_bg, 0xffffff, 0.55);
        }
    } else {
        let ink = 0xf2f4f7;
        if contrast_ratio(p.text, p.panel) < 4.5 || contrast_ratio(p.text, p.bg) < 4.5 {
            p.text = blend_color(ink, p.text, 0.12);
        }
        if contrast_ratio(p.muted, p.panel) < 3.0 {
            p.muted = blend_color(p.text, p.panel, 0.35);
        }
        if contrast_ratio(p.dim, p.panel) < 2.2 {
            p.dim = blend_color(p.text, p.panel, 0.52);
        }
        if contrast_ratio(p.on_control, p.control) < 3.0 {
            p.on_control = blend_color(ink, p.on_control, 0.12);
        }
        if contrast_ratio(p.accent, p.panel) < 3.0 {
            p.accent = lift_luminance(p.accent, 0xffffff, 0.35);
        }
        if contrast_ratio(p.accent_alt, p.panel) < 2.2 {
            p.accent_alt = lift_luminance(p.accent_alt, 0xffffff, 0.28);
        }
        if contrast_ratio(p.cover_bg, p.accent) < 3.0 {
            p.cover_bg = blend_color(0x101216, p.cover_bg, 0.2);
        }
    }
}

/// Linear RGB blend: 0.0 = `base`, 1.0 = `accent`.
pub fn blend_color(base: u32, accent: u32, amount: f32) -> u32 {
    let t = amount.clamp(0.0, 1.0);
    let channel_at = |shift: u32| -> u32 {
        let a = channel(base, shift);
        let b = channel(accent, shift);
        (a + (b - a) * t).round().clamp(0.0, 255.0) as u32
    };
    (channel_at(16) << 16) | (channel_at(8) << 8) | channel_at(0)
}

fn theme_slug(value: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in value.chars() {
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
    slug
}

fn theme_id_part(value: &str, max: usize) -> String {
    let mut part: String = value.chars().take(max).collect();
    while part.ends_with('-') {
        part.pop();
    }
    if part.len() < 2 {
        "theme".to_string()
    } else {
        part
    }
}

pub fn mix_theme_id(base_id: &str, accent_id: &str) -> String {
    let candidate = format!(
        "mix-{}-{}",
        theme_id_part(base_id, 24),
        theme_id_part(accent_id, 24)
    );
    if is_kebab_id(&candidate) {
        candidate
    } else {
        "mix-custom".to_string()
    }
}

/// How one part (group of color slots) is sourced when mixing two themes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixPartMode {
    /// Blend the two themes' slots with the Mix ratio.
    Blend,
    /// Always take the slots from the Base theme.
    Base,
    /// Always take the slots from the Accent theme.
    Accent,
}

impl MixPartMode {
    fn factor(self, t: f32) -> f32 {
        match self {
            MixPartMode::Blend => t,
            MixPartMode::Base => 0.0,
            MixPartMode::Accent => 1.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MixPartMode::Blend => "Mix",
            MixPartMode::Base => "Base",
            MixPartMode::Accent => "Accent",
        }
    }
}

/// Per-part sources for a Mix & Match theme: surfaces (bg/panel/border/control
/// /coverBg), text ramp (text/muted/dim/onControl), accents
/// (accent/accentAlt/glow), fonts and typography scale (`sizes`). Defaults to
/// blending every part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MixParts {
    pub surfaces: MixPartMode,
    pub text: MixPartMode,
    pub accents: MixPartMode,
    /// Fonts cannot be blended: `Blend`/`Base` take the Base theme's fonts,
    /// `Accent` takes the Accent theme's fonts.
    pub fonts: MixPartMode,
    /// Typography scale (`style.textScale`): `Blend` interpolates the two
    /// scales numerically with the Mix ratio, `Base`/`Accent` pick that theme's.
    pub sizes: MixPartMode,
}

impl Default for MixParts {
    fn default() -> Self {
        Self {
            surfaces: MixPartMode::Blend,
            text: MixPartMode::Blend,
            accents: MixPartMode::Blend,
            fonts: MixPartMode::Blend,
            sizes: MixPartMode::Blend,
        }
    }
}

impl MixParts {
    pub fn is_all_blend(&self) -> bool {
        self.surfaces == MixPartMode::Blend
            && self.text == MixPartMode::Blend
            && self.accents == MixPartMode::Blend
            && self.fonts == MixPartMode::Blend
            && self.sizes == MixPartMode::Blend
    }

    pub fn mode(&self, part: &str) -> MixPartMode {
        match part {
            "surfaces" => self.surfaces,
            "text" => self.text,
            "accents" => self.accents,
            "fonts" => self.fonts,
            "sizes" => self.sizes,
            _ => MixPartMode::Blend,
        }
    }

    pub fn set(&mut self, part: &str, mode: MixPartMode) {
        match part {
            "surfaces" => self.surfaces = mode,
            "text" => self.text = mode,
            "accents" => self.accents = mode,
            "fonts" => self.fonts = mode,
            "sizes" => self.sizes = mode,
            _ => {}
        }
    }

    /// Short Korean summary appended to the mixed theme's description
    /// (empty when everything is blended).
    pub fn summary(&self) -> String {
        if self.is_all_blend() {
            return String::new();
        }
        let mut groups = vec![
            format!("표면 {}", self.surfaces.label()),
            format!("텍스트 {}", self.text.label()),
            format!("포인트 {}", self.accents.label()),
        ];
        if self.fonts != MixPartMode::Blend {
            groups.push(format!("폰트 {}", self.fonts.label()));
        }
        if self.sizes != MixPartMode::Blend {
            groups.push(format!("크기 {}", self.sizes.label()));
        }
        format!(" · 파츠: {}", groups.join(" · "))
    }
}

/// All color slots a Mix & Match result can override individually (theme JSON
/// `colors` keys, in display order).
pub const MIX_SLOT_KEYS: [&str; 14] = [
    "bg",
    "panel",
    "panelAlt",
    "border",
    "borderSoft",
    "text",
    "muted",
    "dim",
    "accent",
    "accentAlt",
    "control",
    "onControl",
    "coverBg",
    "glow",
];

/// Per-slot single-color overrides applied after a Mix blend (and after its
/// contrast repair, so explicit user picks are kept verbatim).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixOverrides {
    pub slots: Vec<(&'static str, u32)>,
}

impl MixOverrides {
    pub fn get(&self, key: &str) -> Option<u32> {
        self.slots
            .iter()
            .find(|(slot, _)| *slot == key)
            .map(|(_, value)| *value)
    }

    /// Sets (or replaces) the override for `key`; the slot list keeps a stable
    /// order (first override of a slot, later ones replace in place).
    pub fn set(&mut self, key: &'static str, value: u32) {
        if let Some(entry) = self.slots.iter_mut().find(|(slot, _)| *slot == key) {
            entry.1 = value;
        } else {
            self.slots.push((key, value));
        }
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.slots.len();
        self.slots.retain(|(slot, _)| *slot != key);
        self.slots.len() != before
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Short Korean summary appended to the mixed theme's description, e.g.
    /// ` · 덮어쓰기: text #ff0000, accent #00ff88`.
    pub fn summary(&self) -> String {
        if self.slots.is_empty() {
            return String::new();
        }
        let list: Vec<String> = self
            .slots
            .iter()
            .map(|(slot, value)| format!("{slot} #{value:06x}"))
            .collect();
        format!(" · 덮어쓰기: {}", list.join(", "))
    }
}

/// Reads one color slot of a palette by its theme JSON key.
pub fn mix_slot_get(palette: &Palette, key: &str) -> Option<u32> {
    Some(match key {
        "bg" => palette.bg,
        "panel" => palette.panel,
        "panelAlt" => palette.panel_alt,
        "border" => palette.border,
        "borderSoft" => palette.border_soft,
        "text" => palette.text,
        "muted" => palette.muted,
        "dim" => palette.dim,
        "accent" => palette.accent,
        "accentAlt" => palette.accent_alt,
        "control" => palette.control,
        "onControl" => palette.on_control,
        "coverBg" => palette.cover_bg,
        "glow" => palette.glow,
        _ => return None,
    })
}

/// Writes one color slot of a palette by its theme JSON key.
pub fn mix_slot_set(palette: &mut Palette, key: &str, value: u32) -> bool {
    match key {
        "bg" => palette.bg = value,
        "panel" => palette.panel = value,
        "panelAlt" => palette.panel_alt = value,
        "border" => palette.border = value,
        "borderSoft" => palette.border_soft = value,
        "text" => palette.text = value,
        "muted" => palette.muted = value,
        "dim" => palette.dim = value,
        "accent" => palette.accent = value,
        "accentAlt" => palette.accent_alt = value,
        "control" => palette.control = value,
        "onControl" => palette.on_control = value,
        "coverBg" => palette.cover_bg = value,
        "glow" => palette.glow = value,
        _ => return false,
    }
    true
}

fn truncate_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max).collect()
    }
}

/// Blends every color slot of two themes by `amount` (0 = base, 1 = accent)
/// and returns a preview palette named `Mix: A × B`.
#[allow(dead_code)]
pub fn mix_palettes(base: &Palette, accent: &Palette, amount: f32) -> Palette {
    mix_palettes_with_parts(base, accent, amount, MixParts::default())
}

/// Part-aware variant of [`mix_palettes`]: each part (surfaces, text ramp,
/// accents) can blend with the ratio or be pinned to the Base or Accent theme.
pub fn mix_palettes_with_parts(
    base: &Palette,
    accent: &Palette,
    amount: f32,
    parts: MixParts,
) -> Palette {
    mix_palettes_custom(base, accent, amount, parts, &MixOverrides::default())
}

/// Full Mix & Match pipeline: part blend → contrast repair → per-slot
/// overrides (applied last, verbatim). The description (`about`) is kept
/// within the 160-character theme limit.
pub fn mix_palettes_custom(
    base: &Palette,
    accent: &Palette,
    amount: f32,
    parts: MixParts,
    overrides: &MixOverrides,
) -> Palette {
    let t = amount.clamp(0.0, 1.0);
    let ts = parts.surfaces.factor(t);
    let tx = parts.text.factor(t);
    let ta = parts.accents.factor(t);
    let tf = parts.sizes.factor(t);
    let short = |name: &str| -> String { name.chars().take(16).collect() };
    let base_name = short(base.name);
    let accent_name = short(accent.name);
    let name = leak(format!("Mix: {base_name} × {accent_name}"));
    let summary = format!("{}{}", parts.summary(), overrides.summary());
    let about = leak(truncate_chars(
        format!(
            "{base_name} × {accent_name} · {}% {}{}",
            (t * 100.0).round() as i32,
            accent.name,
            summary
        ),
        160,
    ));
    let tags: Vec<&'static str> = {
        let mut tags = vec![leak("mix".to_string())];
        if !parts.is_all_blend() {
            tags.push(leak("parts".to_string()));
        }
        if !overrides.is_empty() {
            tags.push(leak("override".to_string()));
        }
        tags
    };
    let mut palette = Palette {
        id: leak(mix_theme_id(base.id, accent.id)),
        name,
        author: leak("momsory".to_string()),
        about,
        tags: Box::leak(tags.into_boxed_slice()),
        mode: match parts.surfaces {
            MixPartMode::Accent => accent.mode,
            _ => base.mode,
        },
        // Fonts are never blended: Accent borrows the Accent theme's fonts
        // (whole stacks, so exports keep the fallbacks), Blend/Base keep the
        // Base theme's fonts.
        font_ui: match parts.fonts {
            MixPartMode::Accent => accent.font_ui,
            _ => base.font_ui,
        },
        font_mono: match parts.fonts {
            MixPartMode::Accent => accent.font_mono,
            _ => base.font_mono,
        },
        font_ui_stack: match parts.fonts {
            MixPartMode::Accent => accent.font_ui_stack,
            _ => base.font_ui_stack,
        },
        font_mono_stack: match parts.fonts {
            MixPartMode::Accent => accent.font_mono_stack,
            _ => base.font_mono_stack,
        },
        bg: blend_color(base.bg, accent.bg, ts),
        panel: blend_color(base.panel, accent.panel, ts),
        panel_alt: blend_color(base.panel_alt, accent.panel_alt, ts),
        border: blend_color(base.border, accent.border, ts),
        border_soft: blend_color(base.border_soft, accent.border_soft, ts),
        control: blend_color(base.control, accent.control, ts),
        cover_bg: blend_color(base.cover_bg, accent.cover_bg, ts),
        text: blend_color(base.text, accent.text, tx),
        muted: blend_color(base.muted, accent.muted, tx),
        dim: blend_color(base.dim, accent.dim, tx),
        on_control: blend_color(base.on_control, accent.on_control, tx),
        accent: blend_color(base.accent, accent.accent, ta),
        accent_alt: blend_color(base.accent_alt, accent.accent_alt, ta),
        glow: blend_color(base.glow, accent.glow, ta),
        // Corners, stripes, density and backdrop follow the Base theme; the
        // typography scale, per-role multipliers and per-widget multipliers
        // use the `sizes` Mix part (numeric Blend with the ratio, or
        // Base/Accent picks).
        corner_scale: base.corner_scale,
        stripes: base.stripes,
        density: base.density,
        margin: (base.margin + (accent.margin - base.margin) * tf)
            .clamp(MIN_THEME_MARGIN, MAX_THEME_MARGIN),
        text_scale: (base.text_scale + (accent.text_scale - base.text_scale) * tf)
            .clamp(MIN_TEXT_SCALE, MAX_TEXT_SCALE),
        type_roles: TypeRoles {
            heading: (base.type_roles.heading
                + (accent.type_roles.heading - base.type_roles.heading) * tf)
                .clamp(MIN_ROLE_SCALE, MAX_ROLE_SCALE),
            body: (base.type_roles.body + (accent.type_roles.body - base.type_roles.body) * tf)
                .clamp(MIN_ROLE_SCALE, MAX_ROLE_SCALE),
            caption: (base.type_roles.caption
                + (accent.type_roles.caption - base.type_roles.caption) * tf)
                .clamp(MIN_ROLE_SCALE, MAX_ROLE_SCALE),
        },
        widget_scales: WidgetScales {
            sidebar: (base.widget_scales.sidebar
                + (accent.widget_scales.sidebar - base.widget_scales.sidebar) * tf)
                .clamp(MIN_WIDGET_SCALE, MAX_WIDGET_SCALE),
            playlist: (base.widget_scales.playlist
                + (accent.widget_scales.playlist - base.widget_scales.playlist) * tf)
                .clamp(MIN_WIDGET_SCALE, MAX_WIDGET_SCALE),
            player: (base.widget_scales.player
                + (accent.widget_scales.player - base.widget_scales.player) * tf)
                .clamp(MIN_WIDGET_SCALE, MAX_WIDGET_SCALE),
            pages: (base.widget_scales.pages
                + (accent.widget_scales.pages - base.widget_scales.pages) * tf)
                .clamp(MIN_WIDGET_SCALE, MAX_WIDGET_SCALE),
        },
        motion: base.motion,
        backdrop: base.backdrop,
        backdrop_end: base.backdrop_end,
    };
    if parts.is_all_blend() {
        ensure_legible(&mut palette);
    } else {
        ensure_text_legible(&mut palette);
    }
    for (key, value) in &overrides.slots {
        mix_slot_set(&mut palette, key, *value);
    }
    palette
}

/// Serializes a palette as a portable theme JSON document.
pub fn theme_to_json(palette: &Palette) -> String {
    let mut json = serde_json::json!({
        "momsory": "theme",
        "version": 1,
        "name": palette.name,
        "author": palette.author,
        "about": palette.about,
        "tags": palette.tags,
        "mode": palette.mode,
        "colors": {
            "bg": color_hex(palette.bg),
            "panel": color_hex(palette.panel),
            "panelAlt": color_hex(palette.panel_alt),
            "border": color_hex(palette.border),
            "borderSoft": color_hex(palette.border_soft),
            "text": color_hex(palette.text),
            "muted": color_hex(palette.muted),
            "dim": color_hex(palette.dim),
            "accent": color_hex(palette.accent),
            "accentAlt": color_hex(palette.accent_alt),
            "control": color_hex(palette.control),
            "onControl": color_hex(palette.on_control),
            "coverBg": color_hex(palette.cover_bg),
            "glow": color_hex(palette.glow)
        }
    });
    if palette.stripes
        || (palette.corner_scale - 1.0).abs() > 0.01
        || (palette.density - 1.0).abs() > 0.01
        || (palette.margin - DEFAULT_THEME_MARGIN).abs() > 0.01
        || (palette.text_scale - 1.0).abs() > 0.005
        || !palette.type_roles.is_default()
        || !palette.widget_scales.is_default()
        || palette.motion == Motion::Reduced
        || palette.backdrop == Backdrop::Gradient
    {
        let mut style = serde_json::Map::new();
        let corners = if palette.corner_scale <= 0.01 {
            "square"
        } else if (palette.corner_scale - 0.55).abs() < 0.02 {
            "soft"
        } else if (palette.corner_scale - 1.45).abs() < 0.05 {
            "round"
        } else {
            "default"
        };
        style.insert(
            "corners".to_string(),
            serde_json::Value::String(corners.to_string()),
        );
        if palette.stripes {
            style.insert("stripes".to_string(), serde_json::Value::Bool(true));
        }
        if (palette.density - 1.0).abs() > 0.01 {
            style.insert(
                "density".to_string(),
                serde_json::Value::String("compact".to_string()),
            );
        }
        if (palette.margin - DEFAULT_THEME_MARGIN).abs() > 0.01 {
            let margin = ((palette.margin as f64) * 100.0).round() / 100.0;
            style.insert("margin".to_string(), serde_json::json!(margin));
        }
        if (palette.text_scale - 1.0).abs() > 0.005 {
            let scale = ((palette.text_scale as f64) * 100.0).round() / 100.0;
            style.insert("textScale".to_string(), serde_json::json!(scale));
        }
        if !palette.type_roles.is_default() {
            let mut roles = serde_json::Map::new();
            for (name, value) in [
                ("heading", palette.type_roles.heading),
                ("body", palette.type_roles.body),
                ("caption", palette.type_roles.caption),
            ] {
                if (value - 1.0).abs() > 0.0005 {
                    let rounded = ((value as f64) * 100.0).round() / 100.0;
                    roles.insert(name.to_string(), serde_json::json!(rounded));
                }
            }
            style.insert("typeRoles".to_string(), serde_json::Value::Object(roles));
        }
        if !palette.widget_scales.is_default() {
            let mut widgets = serde_json::Map::new();
            for (name, value) in [
                ("sidebar", palette.widget_scales.sidebar),
                ("playlist", palette.widget_scales.playlist),
                ("player", palette.widget_scales.player),
                ("pages", palette.widget_scales.pages),
            ] {
                if (value - 1.0).abs() > 0.0005 {
                    let rounded = ((value as f64) * 100.0).round() / 100.0;
                    widgets.insert(name.to_string(), serde_json::json!(rounded));
                }
            }
            style.insert(
                "widgetScales".to_string(),
                serde_json::Value::Object(widgets),
            );
        }
        if palette.motion == Motion::Reduced {
            style.insert(
                "motion".to_string(),
                serde_json::Value::String("reduced".to_string()),
            );
        }
        if palette.backdrop == Backdrop::Gradient {
            style.insert(
                "backdrop".to_string(),
                serde_json::Value::String("gradient".to_string()),
            );
        }
        json["style"] = serde_json::Value::Object(style);
    }
    // Export the requested stacks (not the machine-resolved families): a
    // single family stays a string, a fallback stack becomes an array.
    let stack_json = |stack: &[&str]| -> serde_json::Value {
        if stack.len() == 1 {
            serde_json::Value::String(stack[0].to_string())
        } else {
            serde_json::json!(stack)
        }
    };
    if !palette.font_ui_stack.is_empty() || !palette.font_mono_stack.is_empty() {
        let mut fonts = serde_json::Map::new();
        if !palette.font_ui_stack.is_empty() {
            fonts.insert("ui".to_string(), stack_json(palette.font_ui_stack));
        }
        if !palette.font_mono_stack.is_empty() {
            fonts.insert("mono".to_string(), stack_json(palette.font_mono_stack));
        }
        json["fonts"] = serde_json::Value::Object(fonts);
    }
    serde_json::to_string_pretty(&json).unwrap_or_default()
}

/// Parses colors as written in external themes: `#rgb`, `#rgba`, `#rrggbb`
/// or `#rrggbbaa` (alpha is dropped).
fn parse_external_color(value: &str) -> Option<u32> {
    let raw = value.trim().strip_prefix('#')?;
    let hex: String = match raw.len() {
        3 | 4 => raw.chars().take(3).flat_map(|ch| [ch, ch]).collect(),
        6 | 8 => raw.chars().take(6).collect(),
        _ => return None,
    };
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(&hex, 16).ok()
}

fn vscode_pick(colors: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|key| {
        colors
            .get(*key)
            .and_then(serde_json::Value::as_str)
            .and_then(parse_external_color)
    })
}

#[allow(clippy::too_many_arguments)]
fn external_theme_json(
    name: &str,
    author: &str,
    about: &str,
    tags: &[&str],
    mode: &str,
    bg: u32,
    panel: u32,
    text: u32,
    accent: u32,
    optional: &[(&str, Option<u32>)],
) -> String {
    let mut colors = serde_json::Map::new();
    colors.insert("bg".to_string(), serde_json::json!(color_hex(bg)));
    colors.insert("panel".to_string(), serde_json::json!(color_hex(panel)));
    colors.insert("text".to_string(), serde_json::json!(color_hex(text)));
    colors.insert("accent".to_string(), serde_json::json!(color_hex(accent)));
    for (key, value) in optional {
        if let Some(color) = value {
            colors.insert((*key).to_string(), serde_json::json!(color_hex(*color)));
        }
    }
    let mut clamped_name: String = name.trim().chars().take(40).collect();
    if clamped_name.trim().is_empty() {
        clamped_name = "Imported Theme".to_string();
    }
    let json = serde_json::json!({
        "momsory": "theme",
        "version": 1,
        "name": clamped_name,
        "author": author.chars().take(40).collect::<String>(),
        "about": about.chars().take(160).collect::<String>(),
        "tags": tags,
        "mode": mode,
        "colors": serde_json::Value::Object(colors),
    });
    serde_json::to_string_pretty(&json).unwrap_or_default()
}

/// Converts a VS Code color theme (`{ "name", "type", "colors": { "editor.background": ... } }`)
/// into a Momsory theme JSON. Returns `None` when it does not look like one.
fn convert_vscode_theme(value: &serde_json::Value) -> Option<String> {
    let colors = value.get("colors")?.as_object()?;
    let known = [
        "editor.background",
        "editor.foreground",
        "sideBar.background",
        "activityBar.background",
        "button.background",
        "terminal.background",
    ];
    if !colors.keys().any(|key| known.contains(&key.as_str())) {
        return None;
    }
    let bg = vscode_pick(
        colors,
        &[
            "editor.background",
            "sideBar.background",
            "activityBar.background",
            "terminal.background",
        ],
    )?;
    let text = vscode_pick(
        colors,
        &[
            "editor.foreground",
            "foreground",
            "sideBar.foreground",
            "terminal.foreground",
        ],
    )
    .unwrap_or_else(|| {
        if relative_luminance(bg) < 0.4 {
            0xe6e8ee
        } else {
            0x1c2026
        }
    });
    let panel = vscode_pick(
        colors,
        &[
            "sideBar.background",
            "activityBar.background",
            "editorGroupHeader.tabsBackground",
            "editorWidget.background",
            "panel.background",
        ],
    )
    .unwrap_or_else(|| mix(bg, text, 0.06));
    let accent = [
        "focusBorder",
        "button.background",
        "activityBarBadge.background",
        "textLink.foreground",
        "statusBar.background",
    ]
    .iter()
    .filter_map(|key| {
        colors
            .get(*key)
            .and_then(serde_json::Value::as_str)
            .and_then(parse_external_color)
    })
    .find(|color| *color != bg)
    .unwrap_or(0x4c8dff);
    let accent_alt = vscode_pick(
        colors,
        &[
            "button.hoverBackground",
            "activityBarBadge.background",
            "textLink.activeForeground",
            "statusBarItem.hoverBackground",
        ],
    )
    .filter(|color| *color != accent);
    let mode = match value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .map(|kind| kind.to_ascii_lowercase())
        .as_deref()
    {
        Some("light") | Some("hclight") | Some("hc_light") => "light",
        Some("dark") | Some("hc") | Some("hcdark") | Some("hc_dark") => "dark",
        _ => {
            if relative_luminance(bg) < 0.4 {
                "dark"
            } else {
                "light"
            }
        }
    };
    let name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("VS Code Theme");
    Some(external_theme_json(
        name,
        "VS Code",
        "VS Code 색 테마에서 가져옴",
        &["vscode"],
        mode,
        bg,
        panel,
        text,
        accent,
        &[
            (
                "panelAlt",
                vscode_pick(
                    colors,
                    &[
                        "editorGroupHeader.tabsBackground",
                        "tab.inactiveBackground",
                        "editorWidget.background",
                        "input.background",
                    ],
                ),
            ),
            (
                "border",
                vscode_pick(
                    colors,
                    &[
                        "panel.border",
                        "editorGroup.border",
                        "sideBar.border",
                        "activityBar.border",
                    ],
                ),
            ),
            (
                "borderSoft",
                vscode_pick(
                    colors,
                    &["tab.border", "editorGroupHeader.border", "menu.border"],
                ),
            ),
            (
                "muted",
                vscode_pick(
                    colors,
                    &[
                        "descriptionForeground",
                        "sideBar.foreground",
                        "tab.inactiveForeground",
                    ],
                ),
            ),
            (
                "dim",
                vscode_pick(
                    colors,
                    &["disabledForeground", "editorLineNumber.foreground"],
                ),
            ),
            ("accentAlt", accent_alt),
            (
                "control",
                vscode_pick(
                    colors,
                    &[
                        "input.background",
                        "dropdown.background",
                        "button.secondaryBackground",
                    ],
                ),
            ),
            (
                "onControl",
                vscode_pick(
                    colors,
                    &[
                        "input.foreground",
                        "button.foreground",
                        "dropdown.foreground",
                    ],
                ),
            ),
            (
                "coverBg",
                vscode_pick(
                    colors,
                    &[
                        "editorWidget.background",
                        "sideBar.background",
                        "panel.background",
                    ],
                ),
            ),
        ],
    ))
}

/// Converts a Windows Terminal color scheme (`{ "name", "background", "blue": ... }`)
/// into a Momsory theme JSON. Returns `None` when it does not look like one.
fn convert_windows_terminal_scheme(value: &serde_json::Value) -> Option<String> {
    let object = value.as_object()?;
    if object.contains_key("colors") || object.contains_key("momsory") {
        return None;
    }
    let ansi = |key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .and_then(parse_external_color)
    };
    let ansi_keys = [
        "black", "red", "green", "yellow", "blue", "purple", "cyan", "white",
    ];
    if ansi_keys
        .iter()
        .filter(|key| object.get(**key).is_some())
        .count()
        < 2
    {
        return None;
    }
    let bg = object
        .get("background")
        .and_then(serde_json::Value::as_str)
        .and_then(parse_external_color)?;
    let text = object
        .get("foreground")
        .and_then(serde_json::Value::as_str)
        .and_then(parse_external_color)?;
    let dark = relative_luminance(bg) < 0.4;
    let panel = mix(bg, text, 0.07);
    let panel_alt = mix(bg, text, 0.13);
    let border = mix(bg, text, 0.26);
    let border_soft = mix(bg, text, 0.17);
    let muted = mix(text, bg, 0.32);
    let dim = mix(text, bg, 0.52);
    let accent = ansi("blue")
        .or_else(|| ansi("cyan"))
        .filter(|color| *color != bg)
        .or_else(|| {
            object
                .get("cursorColor")
                .and_then(serde_json::Value::as_str)
                .and_then(parse_external_color)
                .filter(|color| *color != bg)
        })
        .unwrap_or(if dark { 0x4c8dff } else { 0x1f6feb });
    let accent_alt = ansi("purple")
        .or_else(|| ansi("magenta"))
        .or_else(|| ansi("cyan"))
        .filter(|color| *color != accent)
        .unwrap_or_else(|| mix(accent, bg, 0.25));
    let control = mix(bg, text, 0.10);
    let name = object
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Windows Terminal Scheme");
    Some(external_theme_json(
        name,
        "Windows Terminal",
        "Windows Terminal 색상 구성표에서 가져옴",
        &["terminal"],
        if dark { "dark" } else { "light" },
        bg,
        panel,
        text,
        accent,
        &[
            ("panelAlt", Some(panel_alt)),
            ("border", Some(border)),
            ("borderSoft", Some(border_soft)),
            ("muted", Some(muted)),
            ("dim", Some(dim)),
            ("accentAlt", Some(accent_alt)),
            ("control", Some(control)),
            ("onControl", Some(text)),
            ("coverBg", Some(mix(bg, text, 0.05))),
        ],
    ))
}

/// Normalizes pasted theme JSON: Momsory theme documents pass through as-is,
/// VS Code color themes and Windows Terminal color schemes are converted into
/// Momsory theme JSON.
/// Largest theme JSON accepted from the clipboard or a picked file (1 MiB).
/// Real themes (including VS Code color themes) are a few KiB; the cap keeps
/// the UI-thread import from parsing unbounded input.
pub const MAX_THEME_IMPORT_BYTES: usize = 1024 * 1024;

fn convert_import_source(source: &str) -> Result<String, String> {
    if source.len() > MAX_THEME_IMPORT_BYTES {
        return Err(format!(
            "테마 JSON이 너무 큽니다 ({}바이트 > 최대 {} KiB)",
            source.len(),
            MAX_THEME_IMPORT_BYTES / 1024
        ));
    }
    // A BOM from Notepad/PowerShell-saved files is dropped here, so a pasted
    // Momsory theme is also written back without one.
    let source = strip_bom(source);
    let value: serde_json::Value =
        serde_json::from_str(source).map_err(|error| format!("테마 JSON 파싱 실패: {error}"))?;
    if value.get("momsory").and_then(serde_json::Value::as_str) == Some("theme") {
        return Ok(source.to_string());
    }
    if let Some(converted) = convert_vscode_theme(&value) {
        return Ok(converted);
    }
    if let Some(converted) = convert_windows_terminal_scheme(&value) {
        return Ok(converted);
    }
    Err("지원하지 않는 테마 JSON입니다 — Momsory 테마, VS Code 색 테마(colors), Windows Terminal 색상 구성표 중 하나를 붙여넣으세요".to_string())
}

/// True when `id` is a bundle theme folder (`<user_dir>/<id>/theme.json`).
/// Such a folder owns its id: `<id>.json` wins over the folder when themes
/// load, so writers that would create a plain `<id>.json` (theme imports, remote
/// installs, plugin `theme-save`) must treat the id as taken instead of
/// shadowing or deleting the bundle.
pub fn is_bundle_theme_dir(user_dir: &Path, id: &str) -> bool {
    user_dir.join(id).join("theme.json").is_file()
}

/// Validates theme JSON pasted by the user, writes it to `<user_dir>/<id>.json`
/// with a fresh id derived from the theme name, and returns the parsed palette.
pub fn import_theme_json(source: &str, user_dir: &Path) -> Result<Palette, String> {
    let converted = convert_import_source(source)?;
    let probe: ThemeFile = serde_json::from_str(&converted)
        .map_err(|error| format!("테마 JSON 파싱 실패: {error}"))?;
    let mut base = theme_slug(&probe.name);
    if base.len() > 48 {
        base.truncate(48);
        while base.ends_with('-') {
            base.pop();
        }
    }
    if !is_kebab_id(&base) {
        base = "imported-theme".to_string();
    }
    // Bundle folders (`<id>/theme.json`) also reserve their id: `<id>.json`
    // wins over the folder when loading, so importing a same-named theme must
    // pick a fresh id instead of shadowing the bundle.
    let exists = |id: &str| -> bool {
        is_builtin_theme(id)
            || user_dir.join(format!("{id}.json")).exists()
            || is_bundle_theme_dir(user_dir, id)
    };
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while exists(&candidate) || !is_kebab_id(&candidate) {
        let tail = format!("-{suffix}");
        let room = 64usize.saturating_sub(tail.len());
        let mut head: String = base.chars().take(room).collect();
        while head.ends_with('-') {
            head.pop();
        }
        candidate = format!("{head}{tail}");
        suffix += 1;
        if suffix > 999 {
            return Err("사용 가능한 테마 id를 찾지 못했습니다".to_string());
        }
    }
    let theme = parse_theme(&converted, &candidate)?;
    fs::create_dir_all(user_dir)
        .map_err(|error| format!("테마 폴더를 만들 수 없습니다: {error}"))?;
    let path = user_dir.join(format!("{candidate}.json"));
    fs::write(&path, converted).map_err(|error| format!("테마 파일을 쓸 수 없습니다: {error}"))?;
    Ok(theme)
}

/// Validates a remote gallery theme JSON whose id is already known (from the
/// gallery index entry / file name) without writing anything. Used before a
/// downloaded theme is installed into `<user>/<id>.json`.
pub fn validate_theme_file(source: &str, id: &str) -> Result<Palette, String> {
    if !is_kebab_id(id) {
        return Err(format!("테마 id가 올바르지 않습니다: '{id}'"));
    }
    parse_theme(source, id)
}

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

/// Pushes the theme into gpui-kit's own semantic colors so its buttons, inputs
/// and sliders follow the active market theme too.
pub fn apply_to_gpui_kit(cx: &mut App, palette: &Palette) {
    Theme::update(cx, |theme| {
        // Theme font tokens: gpui-kit widgets use the UI font / mono font
        // families; an empty `font_ui` keeps the platform default sentinel.
        theme.font_family = if palette.font_ui.is_empty() {
            ".SystemUIFont".into()
        } else {
            palette.font_ui.into()
        };
        theme.mono_font_family = palette.font_mono.into();
        let colors = &mut theme.colors;
        colors.background = color(palette.bg);
        colors.foreground = color(palette.text);
        colors.border = color(palette.border);
        colors.input = color(palette.panel_alt);
        colors.muted = color(palette.panel_alt);
        colors.muted_foreground = color(palette.muted);
        colors.primary = color(palette.accent);
        colors.primary_hover = color(palette.accent);
        colors.primary_active = color(palette.accent_alt);
        colors.primary_foreground = color(palette.on_control);
        colors.secondary = color(palette.control);
        colors.secondary_hover = color(palette.panel_alt);
        colors.secondary_active = color(palette.border);
        colors.secondary_foreground = color(palette.text);
        colors.button_primary = color(palette.accent);
        colors.button_primary_hover = color(palette.accent);
        colors.button_primary_active = color(palette.accent_alt);
        colors.button_primary_foreground = color(palette.cover_bg);
        colors.button_secondary = color(palette.panel_alt);
        colors.button_secondary_hover = color(palette.border_soft);
        colors.button_secondary_active = color(palette.border);
        colors.button_secondary_foreground = color(palette.text);
        colors.accent = color(palette.accent);
        colors.button = color(palette.control);
        colors.button_hover = color(palette.panel_alt);
        colors.button_active = color(palette.border);
        colors.button_foreground = color(palette.text);
        colors.sidebar = color(palette.panel);
        colors.sidebar_foreground = color(palette.text);
        colors.sidebar_border = color(palette.border);
        colors.title_bar = color(palette.panel);
        colors.title_bar_border = color(palette.border_soft);
        colors.slider_bar = color(palette.border);
        colors.slider_thumb = color(palette.accent);
        colors.ring = color(palette.glow);
        colors.list = color(palette.panel);
        colors.list_hover = color(palette.panel_alt);
        colors.list_active = color(palette.border);
        colors.list_active_border = color(palette.accent);
        colors.popover = color(palette.panel);
        colors.popover_foreground = color(palette.text);
        colors.selection = color(palette.accent).opacity(0.35);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_load_and_minimal_theme_derives_missing_colors() {
        let library = load_themes(None);
        assert!(library.warnings.is_empty(), "{:?}", library.warnings);
        assert_eq!(library.themes.len(), 5);
        let ember = library
            .themes
            .iter()
            .find(|theme| theme.id == "ember-slate")
            .expect("ember-slate");
        assert_ne!(ember.panel_alt, ember.panel);
        assert_ne!(ember.muted, ember.text);
        assert_eq!(ember.glow, ember.accent);
        assert_eq!(ember.control, ember.panel_alt);
    }

    #[test]
    fn invalid_theme_reports_actionable_error() {
        let bad = r##"{ "momsory": "theme", "version": 1, "name": "Bad", "colors": { "bg": "#000000", "panel": "nope", "text": "#ffffff", "accent": "#ffaa00" } }"##;
        let error = parse_theme(bad, "bad-theme").expect_err("must fail");
        assert!(error.contains("colors.panel"), "{error}");
        let missing = r##"{ "momsory": "nope", "version": 1, "name": "Bad" }"##;
        assert!(parse_theme(missing, "bad-theme").is_err());

        // Tags: at most 5, 1-16 chars, no link-looking "http…" tags (the
        // check is case-insensitive, matching Theme Studio's lowercased tags).
        let with_tags = |tags: &str| {
            format!(
                r##"{{ "momsory": "theme", "version": 1, "name": "Tags", "tags": {tags}, "colors": {{ "bg": "#000000", "panel": "#111111", "text": "#ffffff", "accent": "#ffaa00" }} }}"##
            )
        };
        let ok = parse_theme(&with_tags(r#"["Dark","a","b","c","d"]"#), "tag-theme")
            .expect("5 valid tags");
        assert_eq!(ok.tags, ["Dark", "a", "b", "c", "d"]);
        assert!(parse_theme(&with_tags(r#"["a","b","c","d","e","f"]"#), "tag-theme").is_err());
        assert!(parse_theme(&with_tags(r#"["12345678901234567"]"#), "tag-theme").is_err());
        assert!(parse_theme(&with_tags(r#"[""]"#), "tag-theme").is_err());
        for link_tag in ["http://x", "https-ish", "HTTP://X", "HttpTool", "HTTPS"] {
            let error = parse_theme(&with_tags(&format!("[\"{link_tag}\"]")), "tag-theme")
                .expect_err("link-looking tag");
            assert!(error.contains("no links"), "{link_tag}: {error}");
        }
    }
    #[test]
    fn bom_prefixed_theme_files_and_imports_are_accepted() {
        let source = "\u{feff}{ \"momsory\": \"theme\", \"version\": 1, \"name\": \"BOM Theme\", \"author\": \"tester\", \"colors\": { \"bg\": \"#101010\", \"panel\": \"#1a1a1a\", \"text\": \"#f5f5f5\", \"accent\": \"#ff8800\" } }";
        let parsed = parse_theme(source, "bom-theme").expect("BOM theme parses");
        assert_eq!(parsed.name, "BOM Theme");
        assert_eq!(parsed.bg, 0x101010);

        let dir = std::env::temp_dir().join(format!("momsory-bom-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // A user theme file saved with a BOM loads without a warning.
        fs::write(dir.join("bom-user.json"), source).unwrap();
        let library = load_themes(Some(&dir));
        assert!(library.warnings.is_empty(), "{:?}", library.warnings);
        assert!(
            library
                .themes
                .iter()
                .any(|theme| theme.id == "bom-user" && theme.name == "BOM Theme")
        );

        // Imported BOM-prefixed themes are written back without a BOM.
        let imported = import_theme_json(source, &dir).expect("BOM import");
        assert_eq!(imported.id, "bom-theme");
        let written = fs::read_to_string(dir.join("bom-theme.json")).unwrap();
        assert!(!written.starts_with('\u{feff}'), "imported file has no BOM");
        assert!(parse_theme(&written, "bom-theme").is_ok());

        // BOM-prefixed VS Code themes also convert.
        let vscode = "\u{feff}{ \"name\": \"BOM Code\", \"type\": \"dark\", \"colors\": { \"editor.background\": \"#101820\", \"editor.foreground\": \"#eef4fa\" } }";
        let converted = import_theme_json(vscode, &dir).expect("BOM vscode import");
        assert_eq!(converted.name, "BOM Code");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_theme_import_sources_are_rejected() {
        let dir =
            std::env::temp_dir().join(format!("momsory-import-size-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let valid = r##"{ "momsory": "theme", "version": 1, "name": "Huge", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##;
        // One byte over the cap (padded with whitespace) is rejected before
        // parsing and writes nothing.
        let mut huge = valid.to_string();
        huge.push_str(&" ".repeat(MAX_THEME_IMPORT_BYTES + 1 - huge.len()));
        let error = import_theme_json(&huge, &dir).expect_err("oversized import");
        assert!(
            error.contains("너무 큽니다") && error.contains("1024 KiB"),
            "{error}"
        );
        assert!(!dir.exists(), "oversized import must not create files");
        // A source of exactly the cap is still accepted.
        let mut exact = valid.to_string();
        exact.push_str(&" ".repeat(MAX_THEME_IMPORT_BYTES - exact.len()));
        assert_eq!(exact.len(), MAX_THEME_IMPORT_BYTES);
        let imported = import_theme_json(&exact, &dir).expect("cap-sized import");
        assert_eq!(imported.id, "huge");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_style_margin_parse_grid_export_and_mix() {
        let base_source = r##"{
            "momsory": "theme", "version": 1, "name": "Margin Base", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let base = parse_theme(base_source, "margin-base").expect("default margin");
        assert!((base.margin - DEFAULT_THEME_MARGIN).abs() < 1e-6);
        assert!((base.corner_radius(12.0) - 12.0).abs() < 1e-6);
        let plain: serde_json::Value =
            serde_json::from_str(&theme_to_json(&base)).expect("plain json");
        assert!(
            plain.get("style").is_none(),
            "default margin is omitted from style: {plain}"
        );

        // margin 0 is grid mode: no outer margin/gap and every corner is square
        // even when style.corners asks for round.
        let grid_source = r##"{
            "momsory": "theme", "version": 1, "name": "Grid", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "corners": "round", "margin": 0 }
        }"##;
        let grid = parse_theme(grid_source, "grid-theme").expect("grid margin");
        assert_eq!(grid.margin, 0.0);
        assert_eq!(grid.corner_radius(12.0), 0.0);
        assert_eq!(grid.corner_radius(999.0), 0.0);
        let grid_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&grid)).expect("grid json");
        assert_eq!(grid_json["style"]["margin"].as_f64(), Some(0.0));
        assert_eq!(grid_json["style"]["corners"].as_str(), Some("round"));
        let reimported = parse_theme(&theme_to_json(&grid), "grid-theme").expect("reimport grid");
        assert_eq!(reimported.margin, 0.0);
        assert_eq!(reimported.corner_radius(12.0), 0.0);

        // Fractional and upper-bound margins are accepted and exported rounded.
        let custom = parse_theme(
            &grid_source.replace("\"margin\": 0", "\"margin\": 8.5"),
            "m85",
        )
        .expect("fractional margin");
        assert!((custom.margin - 8.5).abs() < 1e-6);
        let custom_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&custom)).expect("custom json");
        assert_eq!(custom_json["style"]["margin"].as_f64(), Some(8.5));
        assert!(
            parse_theme(
                &grid_source.replace("\"margin\": 0", "\"margin\": 32"),
                "m32"
            )
            .is_ok()
        );
        for (bad, needle) in [
            (
                grid_source.replace("\"margin\": 0", "\"margin\": -1"),
                "style.margin",
            ),
            (
                grid_source.replace("\"margin\": 0", "\"margin\": 33"),
                "style.margin",
            ),
            (
                grid_source.replace("\"margin\": 0", "\"margin\": \"14\""),
                "invalid type",
            ),
        ] {
            let error = parse_theme(&bad, "bad-margin").expect_err(&bad);
            assert!(error.contains(needle), "{needle}: {error}");
        }

        // The `sizes` Mix part blends margin numerically (Base/Accent picks use
        // tf 0 / 1 through mix_palettes).
        let accent_source = grid_source.replace("\"name\": \"Grid\"", "\"name\": \"Accent Grid\"");
        let accent = parse_theme(&accent_source, "accent-grid").expect("accent grid");
        let blended = mix_palettes(&base, &accent, 0.5);
        assert!((blended.margin - 7.0).abs() < 1e-5);
        let base_only = mix_palettes(&base, &accent, 0.0);
        assert!((base_only.margin - DEFAULT_THEME_MARGIN).abs() < 1e-5);
        let accent_only = mix_palettes(&base, &accent, 1.0);
        assert!(accent_only.margin.abs() < 1e-5);
    }

    #[test]
    fn mix_and_export_import_helpers_roundtrip() {
        let library = load_themes(None);
        let midnight = library
            .themes
            .iter()
            .find(|theme| theme.id == "midnight-studio")
            .expect("midnight");
        let ember = library
            .themes
            .iter()
            .find(|theme| theme.id == "ember-slate")
            .expect("ember");
        assert!(is_builtin_theme("midnight-studio"));
        assert!(!is_builtin_theme("my-theme"));
        assert_eq!(blend_color(0x000000, 0xffffff, 0.5), 0x808080);
        assert_eq!(blend_color(0x112233, 0x445566, 0.0), 0x112233);
        assert_eq!(blend_color(0x112233, 0x445566, 1.0), 0x445566);
        assert_eq!(color_hex(0x0c1117), "#0c1117");

        let mixed = mix_palettes(midnight, ember, 0.5);
        assert_eq!(mixed.id, "mix-midnight-studio-ember-slate");
        assert!(mixed.name.starts_with("Mix: "));
        assert_eq!(mixed.bg, blend_color(midnight.bg, ember.bg, 0.5));
        assert_eq!(
            mixed.accent,
            blend_color(midnight.accent, ember.accent, 0.5)
        );
        assert_eq!(mixed.mode, midnight.mode);
        assert!(mixed.name.chars().count() <= 40);
        assert!(mixed.about.chars().count() <= 160);

        let json = theme_to_json(&mixed);
        let parsed = parse_theme(&json, &mixed.id).expect("roundtrip");
        assert_eq!(parsed.bg, mixed.bg);
        assert_eq!(parsed.accent_alt, mixed.accent_alt);
        assert_eq!(parsed.mode, mixed.mode);
        assert_eq!(parsed.name, mixed.name);

        let dir = std::env::temp_dir().join(format!("momsory-theme-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = import_theme_json(&json, &dir).expect("import 1");
        assert_eq!(first.id, "mix-midnight-studio-ember-slate");
        assert!(dir.join(format!("{}.json", first.id)).is_file());
        let second = import_theme_json(&json, &dir).expect("import 2");
        assert_eq!(second.id, "mix-midnight-studio-ember-slate-2");
        let community = r##"{ "momsory": "theme", "version": 1, "name": "봄날의 테마", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##;
        let imported = import_theme_json(community, &dir).expect("import community");
        assert_eq!(imported.id, "imported-theme");
        assert!(imported.panel_alt != imported.panel);
        assert!(import_theme_json("{ not json", &dir).is_err());
        // An existing bundle folder `<id>/theme.json` also reserves its id:
        // importing a theme with the same slug picks `<id>-2` instead of
        // writing a `<id>.json` that would shadow (and hide) the bundle folder.
        let bundle_dir = dir.join("sunrise");
        fs::create_dir_all(bundle_dir.join("fonts")).unwrap();
        fs::write(
            bundle_dir.join("theme.json"),
            r##"{ "momsory": "theme", "version": 1, "name": "Sunrise", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##,
        )
        .unwrap();
        let sunrise_json = r##"{ "momsory": "theme", "version": 1, "name": "Sunrise", "colors": { "bg": "#202020", "panel": "#2a2a2a", "text": "#f5f5f5", "accent": "#00aaff" } }"##;
        assert!(is_bundle_theme_dir(&dir, "sunrise"));
        assert!(!is_bundle_theme_dir(&dir, "sunrise-2"));
        let imported = import_theme_json(sunrise_json, &dir).expect("import next to bundle");
        assert_eq!(imported.id, "sunrise-2");
        assert!(!dir.join("sunrise.json").exists());
        assert!(dir.join("sunrise-2.json").is_file());
        assert!(
            !is_bundle_theme_dir(&dir, "sunrise-2"),
            "a plain <id>.json is not a bundle folder"
        );
        // Both the bundle folder theme and the imported copy load distinctly.
        let library = load_themes(Some(&dir));
        assert!(library.warnings.is_empty(), "{:?}", library.warnings);
        let ids: Vec<&str> = library.themes.iter().map(|theme| theme.id).collect();
        assert!(ids.contains(&"sunrise"), "{ids:?}");
        assert!(ids.contains(&"sunrise-2"), "{ids:?}");
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn mix_legibility_repairs_dark_light_blends() {
        let library = load_themes(None);
        let midnight = *library
            .themes
            .iter()
            .find(|theme| theme.id == "midnight-studio")
            .expect("midnight");
        let odyssey = *library
            .themes
            .iter()
            .find(|theme| theme.id == "odyssey-paper")
            .expect("odyssey");
        for (base, accent) in [(midnight, odyssey), (odyssey, midnight)] {
            for ratio in [0.3f32, 0.5, 0.7] {
                let mixed = mix_palettes(&base, &accent, ratio);
                let dark = relative_luminance(mixed.bg) < 0.4;
                assert!(
                    contrast_ratio(mixed.text, mixed.panel) >= 4.5,
                    "text contrast at {ratio}: {}",
                    contrast_ratio(mixed.text, mixed.panel)
                );
                assert!(
                    contrast_ratio(mixed.text, mixed.bg) >= 4.5,
                    "text/bg contrast at {ratio}"
                );
                assert!(
                    contrast_ratio(mixed.muted, mixed.panel) >= 3.0,
                    "muted contrast at {ratio}: {}",
                    contrast_ratio(mixed.muted, mixed.panel)
                );
                assert!(contrast_ratio(mixed.dim, mixed.panel) >= 2.0);
                if dark {
                    assert!(relative_luminance(mixed.panel) <= 0.101);
                    assert!(relative_luminance(mixed.panel_alt) <= 0.141);
                    assert!(relative_luminance(mixed.panel_alt) >= relative_luminance(mixed.bg));
                } else {
                    assert!(relative_luminance(mixed.panel) >= 0.619);
                }
            }
        }
        let same = mix_palettes(&midnight, &midnight, 0.5);
        assert_eq!(same.bg, midnight.bg);
        assert_eq!(same.accent, midnight.accent);
    }
    #[test]
    fn vscode_color_theme_imports_into_user_themes() {
        let vscode_dark = r##"{
            "name": "Harbor Dark",
            "type": "dark",
            "colors": {
                "editor.background": "#10161d",
                "editor.foreground": "#d6deeb",
                "sideBar.background": "#16202b",
                "editorGroupHeader.tabsBackground": "#1b2733",
                "focusBorder": "#4aa3ff",
                "button.hoverBackground": "#6cb6ff",
                "input.background": "#223040",
                "descriptionForeground": "#8b9bb0",
                "editorLineNumber.foreground": "#5c6c80",
                "editorWidget.background": "#131c26"
            },
            "tokenColors": []
        }"##;
        let dir =
            std::env::temp_dir().join(format!("momsory-vscode-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let theme = import_theme_json(vscode_dark, &dir).expect("vscode import");
        assert_eq!(theme.id, "harbor-dark");
        assert_eq!(theme.name, "Harbor Dark");
        assert_eq!(theme.author, "VS Code");
        assert_eq!(theme.mode, "dark");
        assert_eq!(theme.bg, 0x10161d);
        assert_eq!(theme.panel, 0x16202b);
        assert_eq!(theme.panel_alt, 0x1b2733);
        assert_eq!(theme.text, 0xd6deeb);
        assert_eq!(theme.accent, 0x4aa3ff);
        assert_eq!(theme.accent_alt, 0x6cb6ff);
        assert_eq!(theme.control, 0x223040);
        assert_eq!(theme.cover_bg, 0x131c26);
        let saved = fs::read_to_string(dir.join("harbor-dark.json")).expect("saved");
        let json: serde_json::Value = serde_json::from_str(&saved).expect("json");
        assert_eq!(json["momsory"], "theme");
        assert_eq!(json["colors"]["bg"], "#10161d");
        let library = load_themes(Some(&dir));
        assert!(library.warnings.is_empty(), "{:?}", library.warnings);
        assert!(library.themes.iter().any(|item| item.id == "harbor-dark"));

        // Light VS Code themes map type/bright background to mode=light.
        let vscode_light = r##"{
            "name": "Harbor Light",
            "type": "light",
            "colors": {
                "editor.background": "#fbfbfa",
                "editor.foreground": "#2b2b2b",
                "sideBar.background": "#f2f2ef",
                "button.background": "#1f6feb"
            }
        }"##;
        let light = import_theme_json(vscode_light, &dir).expect("vscode light");
        assert_eq!(light.id, "harbor-light");
        assert_eq!(light.mode, "light");
        assert_eq!(light.bg, 0xfbfbfa);
        assert_eq!(light.text, 0x2b2b2b);
        assert_eq!(light.accent, 0x1f6feb);

        // A theme without recognizable VS Code workbench colors is rejected.
        let not_a_theme = r##"{ "colors": { "foo": "#112233" } }"##;
        assert!(import_theme_json(not_a_theme, &dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_terminal_scheme_imports_with_ansi_accent() {
        let scheme = r##"{
            "name": "Terminal Fall",
            "background": "#0c0c0c",
            "foreground": "#cccccc",
            "cursorColor": "#ffffff",
            "black": "#0c0c0c",
            "red": "#c50f1f",
            "green": "#13a10e",
            "yellow": "#c19c00",
            "blue": "#0037da",
            "purple": "#881798",
            "cyan": "#3a96dd",
            "white": "#cccccc",
            "brightBlack": "#767676",
            "brightBlue": "#3b78ff"
        }"##;
        let dir =
            std::env::temp_dir().join(format!("momsory-terminal-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let theme = import_theme_json(scheme, &dir).expect("terminal import");
        assert_eq!(theme.id, "terminal-fall");
        assert_eq!(theme.name, "Terminal Fall");
        assert_eq!(theme.author, "Windows Terminal");
        assert_eq!(theme.mode, "dark");
        assert_eq!(theme.bg, 0x0c0c0c);
        assert_eq!(theme.text, 0xcccccc);
        assert_eq!(theme.accent, 0x0037da, "ANSI blue beats the white cursor");
        assert_eq!(theme.accent_alt, 0x881798, "ANSI purple");
        assert!(relative_luminance(theme.panel) > relative_luminance(theme.bg));
        assert!(relative_luminance(theme.panel_alt) > relative_luminance(theme.panel));
        assert!(relative_luminance(theme.muted) > relative_luminance(theme.bg));
        assert_eq!(theme.tags, &["terminal"]);
        let saved: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(dir.join("terminal-fall.json")).expect("saved"),
        )
        .expect("json");
        assert_eq!(saved["momsory"], "theme");
        assert_eq!(saved["colors"]["accent"], "#0037da");
        assert_eq!(saved["colors"]["accentAlt"], "#881798");
        // External colors may carry an alpha suffix; it is dropped.
        assert_eq!(parse_external_color("#11223380"), Some(0x112233));
        assert_eq!(parse_external_color("#abc"), Some(0xaabbcc));
        assert_eq!(parse_external_color("red"), None);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn mix_parts_pin_groups_to_base_or_accent_and_repair_text() {
        let library = load_themes(None);
        let midnight = *library
            .themes
            .iter()
            .find(|theme| theme.id == "midnight-studio")
            .expect("midnight");
        let odyssey = *library
            .themes
            .iter()
            .find(|theme| theme.id == "odyssey-paper")
            .expect("odyssey");

        // Default parts reproduce the plain blend exactly.
        let plain = mix_palettes(&midnight, &odyssey, 0.5);
        let default_parts = mix_palettes_with_parts(&midnight, &odyssey, 0.5, MixParts::default());
        assert_eq!(default_parts.bg, plain.bg);
        assert_eq!(default_parts.panel, plain.panel);
        assert_eq!(default_parts.text, plain.text);
        assert_eq!(default_parts.accent, plain.accent);
        assert_eq!(default_parts.mode, midnight.mode);
        assert_eq!(default_parts.tags, &["mix"]);

        // Accent surfaces (Odyssey's cream panels + dark bg), Base text and
        // Base accents: panels/accent stay verbatim, text is repaired to dark
        // ink on the light panels, accent is darkened to stay legible.
        let parts = MixParts {
            surfaces: MixPartMode::Accent,
            text: MixPartMode::Base,
            accents: MixPartMode::Base,
            fonts: MixPartMode::Blend,
            sizes: MixPartMode::Blend,
        };
        let themed = mix_palettes_with_parts(&midnight, &odyssey, 0.5, parts);
        assert_eq!(themed.bg, odyssey.bg);
        assert_eq!(themed.panel, odyssey.panel);
        assert_eq!(themed.panel_alt, odyssey.panel_alt);
        assert_eq!(themed.border, odyssey.border);
        assert_eq!(themed.control, odyssey.control);
        assert_eq!(themed.cover_bg, odyssey.cover_bg);
        assert_eq!(themed.mode, "light");
        assert_eq!(themed.tags, &["mix", "parts"]);
        assert!(themed.about.contains("표면 Accent"), "{}", themed.about);
        assert!(themed.about.contains("텍스트 Base"), "{}", themed.about);
        assert!(themed.about.contains("포인트 Base"), "{}", themed.about);
        assert!(themed.about.chars().count() <= 160);
        assert!(contrast_ratio(themed.text, themed.panel) >= 4.5);
        assert!(
            relative_luminance(themed.text) < 0.3,
            "dark ink on cream panel"
        );
        assert!(contrast_ratio(themed.muted, themed.panel) >= 3.0);
        assert!(contrast_ratio(themed.dim, themed.panel) >= 2.2);
        assert!(relative_luminance(themed.accent) < relative_luminance(midnight.accent));

        // Base surfaces (dark), Accent text and Accent accents: the light
        // surfaces stay, dark text is repaired to light ink, Odyssey's orange
        // accent survives on the dark panel.
        let parts = MixParts {
            surfaces: MixPartMode::Base,
            text: MixPartMode::Accent,
            accents: MixPartMode::Accent,
            fonts: MixPartMode::Blend,
            sizes: MixPartMode::Blend,
        };
        let dark = mix_palettes_with_parts(&midnight, &odyssey, 0.5, parts);
        assert_eq!(dark.bg, midnight.bg);
        assert_eq!(dark.panel, midnight.panel);
        assert_eq!(dark.panel_alt, midnight.panel_alt);
        assert_eq!(dark.accent, odyssey.accent);
        assert_eq!(dark.accent_alt, odyssey.accent_alt);
        assert_eq!(dark.mode, midnight.mode);
        assert!(contrast_ratio(dark.text, dark.panel) >= 4.5);
        assert!(
            relative_luminance(dark.text) > 0.6,
            "light ink on dark panel"
        );
        assert!(contrast_ratio(dark.muted, dark.panel) >= 3.0);
        assert!(contrast_ratio(dark.accent, dark.panel) >= 3.0);

        // Setting parts by name and summary text.
        let mut custom = MixParts::default();
        assert!(custom.is_all_blend());
        assert_eq!(custom.summary(), "");
        custom.set("text", MixPartMode::Accent);
        assert_eq!(custom.mode("text"), MixPartMode::Accent);
        assert!(!custom.is_all_blend());
        assert!(custom.summary().contains("텍스트 Accent"));
        assert_eq!(MixPartMode::Base.label(), "Base");
    }

    #[test]
    fn mix_single_slot_overrides_apply_last_and_stay_exportable() {
        let library = load_themes(None);
        let midnight = *library
            .themes
            .iter()
            .find(|theme| theme.id == "midnight-studio")
            .expect("midnight");
        let odyssey = *library
            .themes
            .iter()
            .find(|theme| theme.id == "odyssey-paper")
            .expect("odyssey");

        // Every slot key round-trips through mix_slot_get / mix_slot_set.
        let mut probe = midnight;
        for key in super::MIX_SLOT_KEYS {
            let original = super::mix_slot_get(&probe, key).expect(key);
            assert!(super::mix_slot_set(&mut probe, key, 0x123456));
            assert_eq!(super::mix_slot_get(&probe, key), Some(0x123456));
            assert!(super::mix_slot_set(&mut probe, key, original));
        }
        assert!(!super::mix_slot_set(&mut probe, "nope", 1));
        assert_eq!(super::mix_slot_get(&probe, "nope"), None);

        let mut overrides = MixOverrides::default();
        assert!(overrides.is_empty());
        assert_eq!(overrides.summary(), "");
        assert_eq!(overrides.get("accent"), None);
        overrides.set("accent", 0x00ff88);
        overrides.set("text", 0xff00aa);
        assert_eq!(overrides.get("accent"), Some(0x00ff88));
        overrides.set("accent", 0x0000ff);
        assert_eq!(overrides.get("accent"), Some(0x0000ff));
        assert_eq!(overrides.slots.len(), 2, "replace in place");
        assert_eq!(overrides.slots[0].0, "accent");
        assert!(overrides.summary().contains("accent #0000ff"));
        assert!(overrides.summary().contains("text #ff00aa"));

        // The override is applied after contrast repair, so it stays verbatim
        // even when it hurts contrast (mixing cream panels + accent may repair
        // the text otherwise).
        let parts = MixParts {
            surfaces: MixPartMode::Accent,
            text: MixPartMode::Base,
            accents: MixPartMode::Base,
            fonts: MixPartMode::Blend,
            sizes: MixPartMode::Blend,
        };
        let repaired = mix_palettes_with_parts(&midnight, &odyssey, 0.5, parts);
        assert_ne!(repaired.text, 0xff00aa);
        let custom = super::mix_palettes_custom(&midnight, &odyssey, 0.5, parts, &overrides);
        assert_eq!(custom.accent, 0x0000ff);
        assert_eq!(custom.text, 0xff00aa);
        // Everything else matches the part-blended result.
        assert_eq!(custom.bg, repaired.bg);
        assert_eq!(custom.panel, repaired.panel);
        assert_eq!(custom.muted, repaired.muted);
        assert_eq!(custom.accent_alt, repaired.accent_alt);
        assert!(custom.tags.contains(&"mix"));
        assert!(custom.tags.contains(&"parts"));
        assert!(custom.tags.contains(&"override"));
        assert!(
            custom
                .about
                .contains("덮어쓰기: accent #0000ff, text #ff00aa"),
            "{}",
            custom.about
        );
        assert!(custom.about.chars().count() <= 160);

        // Without parts, overrides still get the override tag but no parts tag.
        let only_override =
            super::mix_palettes_custom(&midnight, &odyssey, 0.5, MixParts::default(), &overrides);
        assert_eq!(only_override.accent, 0x0000ff);
        assert_eq!(only_override.text, 0xff00aa);
        assert!(only_override.tags.contains(&"override"));
        assert!(!only_override.tags.contains(&"parts"));

        // Export → import round-trips the overridden colors (valid theme JSON).
        let json = theme_to_json(&custom);
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed["colors"]["accent"], "#0000ff");
        assert_eq!(parsed["colors"]["text"], "#ff00aa");
        let parsed_theme = parse_theme(&json, "mix-override-test").expect("valid theme");
        assert_eq!(parsed_theme.accent, 0x0000ff);
        assert_eq!(parsed_theme.text, 0xff00aa);

        // remove() drops one slot and keeps the rest.
        assert!(overrides.remove("accent"));
        assert_eq!(overrides.get("accent"), None);
        assert_eq!(overrides.get("text"), Some(0xff00aa));
        assert!(!overrides.remove("accent"));
    }

    #[test]
    fn theme_fonts_parse_validate_export_and_mix_by_source() {
        let base_theme = |name: &str, fonts: &str| {
            format!(
                r##"{{
  "momsory": "theme",
  "version": 1,
  "name": "{name}",
  "colors": {{ "bg": "#101418", "panel": "#171d24", "text": "#eef2f6", "accent": "#ffa42b" }}{fonts}
}}"##
            )
        };
        // Defaults when `fonts` is absent.
        let plain = parse_theme(&base_theme("Plain Theme", ""), "plain-theme").unwrap();
        assert_eq!(plain.font_ui, super::DEFAULT_FONT_UI);
        assert_eq!(plain.font_mono, super::DEFAULT_FONT_MONO);
        assert_eq!(plain.font_mono, "Cascadia Mono");
        let json = theme_to_json(&plain);
        assert!(
            !json.contains("\"fonts\""),
            "default fonts are omitted: {json}"
        );

        // Explicit ui + mono families (trimmed), partial `fonts` keeps defaults.
        let styled = parse_theme(
            &base_theme(
                "Styled Theme",
                r#", "fonts": { "ui": "  Segoe UI  ", "mono": "JetBrains Mono" }"#,
            ),
            "styled-theme",
        )
        .unwrap();
        assert_eq!(styled.font_ui, "Segoe UI");
        assert_eq!(styled.font_mono, "JetBrains Mono");
        let styled_json = theme_to_json(&styled);
        let parsed: serde_json::Value = serde_json::from_str(&styled_json).unwrap();
        assert_eq!(parsed["fonts"]["ui"], "Segoe UI");
        assert_eq!(parsed["fonts"]["mono"], "JetBrains Mono");
        let roundtrip = parse_theme(&styled_json, "styled-theme").unwrap();
        assert_eq!(roundtrip.font_ui, "Segoe UI");
        assert_eq!(roundtrip.font_mono, "JetBrains Mono");
        let ui_only = parse_theme(
            &base_theme("UI Only", r#", "fonts": { "ui": "Inter" }"#),
            "ui-only",
        )
        .unwrap();
        assert_eq!(ui_only.font_ui, "Inter");
        assert_eq!(ui_only.font_mono, "Cascadia Mono");
        let mono_only_json = theme_to_json(&ui_only);
        let parsed: serde_json::Value = serde_json::from_str(&mono_only_json).unwrap();
        assert_eq!(parsed["fonts"]["ui"], "Inter");
        assert!(parsed["fonts"].get("mono").is_none());
        let mono_only = parse_theme(
            &base_theme("Mono Only", r#", "fonts": { "mono": "Consolas" }"#),
            "mono-only",
        )
        .unwrap();
        assert_eq!(mono_only.font_ui, "");
        assert_eq!(mono_only.font_mono, "Consolas");
        let parsed: serde_json::Value = serde_json::from_str(&theme_to_json(&mono_only)).unwrap();
        assert_eq!(parsed["fonts"]["mono"], "Consolas");
        assert!(parsed["fonts"].get("ui").is_none());

        // Invalid font tokens are rejected with clear messages.
        for (fonts, needle) in [
            (r#", "fonts": { "ui": "" }"#, "fonts.ui"),
            (r#", "fonts": { "ui": "   " }"#, "fonts.ui"),
            (r#", "fonts": { "mono": "Bad; font" }"#, "fonts.mono"),
            (r#", "fonts": { "ui": ".Hidden" }"#, "must not start"),
            (r#", "fonts": { "ui": "Inter\\" }"#, "fonts.ui"),
            (
                r#", "fonts": { "ui": "Inter", "serif": "Georgia" }"#,
                "serif",
            ),
        ] {
            let error = parse_theme(&base_theme("Bad Fonts", fonts), "bad-fonts").unwrap_err();
            assert!(error.contains(needle), "fonts={fonts}: {error}");
        }
        let long = "A".repeat(49);
        assert!(
            parse_theme(
                &base_theme("Long Font", &format!(r#", "fonts": {{ "ui": "{long}" }}"#)),
                "long-font"
            )
            .unwrap_err()
            .contains("48")
        );

        // Mixing: fonts follow the `fonts` part mode (Blend/Base = Base fonts,
        // Accent = Accent fonts); nothing is blended.
        let accent_theme = styled;
        let blended = mix_palettes_with_parts(&plain, &accent_theme, 0.5, MixParts::default());
        assert_eq!(blended.font_ui, "");
        assert_eq!(blended.font_mono, "Cascadia Mono");
        let from_accent = mix_palettes_with_parts(
            &plain,
            &accent_theme,
            0.5,
            MixParts {
                fonts: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert_eq!(from_accent.font_ui, "Segoe UI");
        assert_eq!(from_accent.font_mono, "JetBrains Mono");
        assert!(
            from_accent.tags.contains(&"parts"),
            "fonts use the parts pipeline"
        );
        assert!(
            from_accent.about.contains("폰트 Accent"),
            "{}",
            from_accent.about
        );
        assert!(from_accent.about.chars().count() <= 160);
        // Accent fonts + Base colors; exported JSON keeps the fonts and
        // re-imports as a valid theme.
        let exported = theme_to_json(&from_accent);
        let parsed: serde_json::Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(parsed["fonts"]["ui"], "Segoe UI");
        assert_eq!(parsed["fonts"]["mono"], "JetBrains Mono");
        let reimported = parse_theme(&exported, "mix-font-test").unwrap();
        assert_eq!(reimported.font_ui, "Segoe UI");
        assert_eq!(reimported.font_mono, "JetBrains Mono");
        // Accent with Base fonts when the Accent theme has no fonts: keeps
        // Base fonts (no empty overwrite for ui, default mono).
        let accent_plain = mix_palettes_with_parts(
            &accent_theme,
            &plain,
            0.5,
            MixParts {
                fonts: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert_eq!(accent_plain.font_ui, "");
        assert_eq!(accent_plain.font_mono, "Cascadia Mono");
        // mode/set handle the fonts part and summary mentions it only when set.
        let mut parts = MixParts::default();
        assert!(parts.is_all_blend());
        parts.set("fonts", MixPartMode::Accent);
        assert_eq!(parts.mode("fonts"), MixPartMode::Accent);
        assert!(!parts.is_all_blend());
        assert!(
            parts.summary().contains("폰트 Accent"),
            "{}",
            parts.summary()
        );
        assert!(!MixParts::default().summary().contains("폰트"));
    }

    #[test]
    fn font_stacks_parse_validate_resolve_export_and_mix() {
        let base_theme = |name: &str, fonts: &str| {
            format!(
                r##"{{
  "momsory": "theme",
  "version": 1,
  "name": "{name}",
  "colors": {{ "bg": "#101418", "panel": "#171d24", "text": "#eef2f6", "accent": "#ffa42b" }}{fonts}
}}"##
            )
        };
        // A stack: the first entry is the primary family until resolution,
        // the whole list is kept for export, duplicates/whitespace are cleaned.
        let stacked = parse_theme(
            &base_theme(
                "Stacked Theme",
                r#", "fonts": { "ui": [" Missing Sans ", "Segoe UI", "Segoe UI", "Malgun Gothic"], "mono": ["Hack", "Consolas"] }"#,
            ),
            "stacked-theme",
        )
        .unwrap();
        assert_eq!(
            stacked.font_ui_stack,
            ["Missing Sans", "Segoe UI", "Malgun Gothic"]
        );
        assert_eq!(stacked.font_ui, "Missing Sans");
        assert_eq!(stacked.font_mono_stack, ["Hack", "Consolas"]);
        assert_eq!(stacked.font_mono, "Hack");
        let exported = theme_to_json(&stacked);
        let json: serde_json::Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(
            json["fonts"]["ui"],
            serde_json::json!(["Missing Sans", "Segoe UI", "Malgun Gothic"])
        );
        assert_eq!(
            json["fonts"]["mono"],
            serde_json::json!(["Hack", "Consolas"])
        );
        let roundtrip = parse_theme(&exported, "stacked-theme").unwrap();
        assert_eq!(roundtrip.font_ui_stack, stacked.font_ui_stack);
        assert_eq!(roundtrip.font_mono_stack, stacked.font_mono_stack);

        // A one-element stack is the same as a plain string and exports as one.
        let single = parse_theme(
            &base_theme("Single Stack", r#", "fonts": { "ui": ["Inter"] }"#),
            "single-stack",
        )
        .unwrap();
        assert_eq!(single.font_ui_stack, ["Inter"]);
        let json: serde_json::Value = serde_json::from_str(&theme_to_json(&single)).unwrap();
        assert_eq!(json["fonts"]["ui"], "Inter");
        assert!(json["fonts"].get("mono").is_none());

        // Resolution: first available family wins; defaults when none is.
        let resolved = resolve_palette_fonts(&stacked, |family| {
            family == "Segoe UI" || family == "Consolas"
        });
        assert_eq!(resolved.font_ui, "Segoe UI");
        assert_eq!(resolved.font_mono, "Consolas");
        assert_eq!(
            resolved.font_ui_stack, stacked.font_ui_stack,
            "stacks survive resolution"
        );
        assert_eq!(resolved.font_mono_stack, stacked.font_mono_stack);
        // Export after resolution still lists the requested stack.
        let json: serde_json::Value = serde_json::from_str(&theme_to_json(&resolved)).unwrap();
        assert_eq!(
            json["fonts"]["ui"],
            serde_json::json!(["Missing Sans", "Segoe UI", "Malgun Gothic"])
        );
        let unresolved = resolve_palette_fonts(&stacked, |_| false);
        assert_eq!(unresolved.font_ui, super::DEFAULT_FONT_UI);
        assert_eq!(unresolved.font_mono, super::DEFAULT_FONT_MONO);
        let plain = parse_theme(&base_theme("Plain", ""), "plain-theme").unwrap();
        let plain_resolved = resolve_palette_fonts(&plain, |_| true);
        assert_eq!(plain_resolved.font_ui, super::DEFAULT_FONT_UI);
        assert_eq!(plain_resolved.font_mono, super::DEFAULT_FONT_MONO);
        assert_eq!(
            super::resolve_font_stack(&["A", "B", "C"], |family| family == "B" || family == "C"),
            Some("B")
        );
        assert_eq!(super::resolve_font_stack(&[], |_| true), None);
        assert_eq!(super::resolve_font_stack(&["A", "B"], |_| false), None);

        // Invalid stacks are rejected with messages naming the field.
        let five = r#", "fonts": { "ui": ["A1", "A2", "A3", "A4", "A5"] }"#;
        for (fonts, needle) in [
            (r#", "fonts": { "ui": [] }"#, "fonts.ui"),
            (five, "1-4"),
            (r#", "fonts": { "mono": ["Hack", 5] }"#, "fonts.mono"),
            (r#", "fonts": { "ui": 7 }"#, "fonts.ui"),
            (r#", "fonts": { "ui": ["Inter", ""] }"#, "fonts.ui"),
            (
                r#", "fonts": { "mono": ["Hack", "Bad;Mono"] }"#,
                "fonts.mono",
            ),
        ] {
            let error = parse_theme(&base_theme("Bad Stack", fonts), "bad-stack").unwrap_err();
            assert!(error.contains(needle), "fonts={fonts}: {error}");
        }

        // Mix keeps whole stacks: Base fonts by default, Accent fonts when the
        // fonts part is pinned to Accent.
        let accent = parse_theme(
            &base_theme("Accent Stack", r#", "fonts": { "mono": "JetBrains Mono" }"#),
            "accent-stack",
        )
        .unwrap();
        let blended = mix_palettes_with_parts(&plain, &accent, 0.5, MixParts::default());
        assert!(blended.font_ui_stack.is_empty());
        assert!(blended.font_mono_stack.is_empty());
        assert_eq!(blended.font_mono, "Cascadia Mono");
        let from_accent = mix_palettes_with_parts(
            &plain,
            &accent,
            0.5,
            MixParts {
                fonts: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert_eq!(from_accent.font_mono_stack, ["JetBrains Mono"]);
        let from_base = mix_palettes_with_parts(
            &stacked,
            &accent,
            0.5,
            MixParts {
                fonts: MixPartMode::Base,
                ..MixParts::default()
            },
        );
        assert_eq!(from_base.font_ui_stack, stacked.font_ui_stack);
        assert_eq!(from_base.font_mono_stack, stacked.font_mono_stack);
    }

    #[test]
    fn load_themes_reads_bundle_folders_and_reports_duplicates() {
        let dir =
            std::env::temp_dir().join(format!("momsory-theme-bundle-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("folder-theme").join("fonts")).unwrap();
        fs::create_dir_all(dir.join("dup-theme")).unwrap();
        fs::write(
            dir.join("folder-theme").join("theme.json"),
            r##"{ "momsory": "theme", "version": 1, "name": "Folder Theme", "fonts": { "ui": ["Tuffy", "Georgia"] }, "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##,
        )
        .unwrap();
        fs::write(
            dir.join("dup-theme.json"),
            r##"{ "momsory": "theme", "version": 1, "name": "Plain Dup", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##,
        )
        .unwrap();
        fs::write(
            dir.join("dup-theme").join("theme.json"),
            r##"{ "momsory": "theme", "version": 1, "name": "Folder Dup", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##,
        )
        .unwrap();
        // Folders without theme.json (cache, fonts, plugins) and folders with
        // invalid ids are ignored.
        fs::create_dir_all(dir.join("theme-gallery")).unwrap();
        fs::create_dir_all(dir.join("Not_A_Theme")).unwrap();
        fs::write(dir.join("Not_A_Theme").join("theme.json"), "{}").unwrap();
        // An oversized theme.json is skipped with a warning.
        fs::create_dir_all(dir.join("huge-theme")).unwrap();
        fs::write(
            dir.join("huge-theme").join("theme.json"),
            "x".repeat(super::MAX_THEME_FILE_BYTES as usize + 1),
        )
        .unwrap();

        let library = load_themes(Some(&dir));
        let folder = library
            .themes
            .iter()
            .find(|theme| theme.id == "folder-theme")
            .expect("folder theme");
        assert_eq!(folder.name, "Folder Theme");
        assert_eq!(folder.font_ui_stack, ["Tuffy", "Georgia"]);
        let dups: Vec<_> = library
            .themes
            .iter()
            .filter(|theme| theme.id == "dup-theme")
            .collect();
        assert_eq!(dups.len(), 1);
        assert_eq!(
            dups[0].name, "Plain Dup",
            "<id>.json wins over <id>/theme.json"
        );
        assert!(
            !library
                .themes
                .iter()
                .any(|theme| theme.id == "huge-theme" || theme.id == "Not_A_Theme")
        );
        assert!(
            library
                .warnings
                .iter()
                .any(|warning| warning.contains("dup-theme/theme.json") && warning.contains("이미")),
            "{:?}",
            library.warnings
        );
        assert!(
            library.warnings.iter().any(|warning| {
                warning.contains("huge-theme/theme.json") && warning.contains("너무 큽니다")
            }),
            "{:?}",
            library.warnings
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_style_corners_and_stripes_parse_export_and_mix() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Style Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "corners": "round", "stripes": true }
        }"##;
        let theme = parse_theme(source, "style-test").expect("style theme");
        assert!((theme.corner_scale - 1.45).abs() < 1e-6);
        assert!(theme.stripes);
        assert!((theme.corner_radius(10.0) - 14.5).abs() < 1e-4);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(json["style"]["corners"], "round");
        assert_eq!(json["style"]["stripes"], true);
        let reimported = parse_theme(&exported, "style-test").expect("reimport style");
        assert!(reimported.stripes);
        assert!((reimported.corner_scale - 1.45).abs() < 1e-6);

        // Square corners clamp every radius to zero; soft scales by 0.55.
        let square_source = source.replace("round", "square");
        let square = parse_theme(&square_source, "style-square").expect("square");
        assert_eq!(square.corner_radius(14.0), 0.0);
        assert!(square.stripes);
        let soft = parse_theme(&source.replace("round", "soft"), "style-soft").expect("soft");
        assert!((soft.corner_radius(10.0) - 5.5).abs() < 1e-4);

        // Default style has no `style` key in the canonical export.
        let default_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(default_source, "plain-theme").expect("plain");
        assert_eq!(plain.corner_scale, 1.0);
        assert!(!plain.stripes);
        let plain_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&plain)).expect("plain json");
        assert!(plain_json.get("style").is_none());

        // Invalid corner names and unknown style fields are rejected.
        assert!(parse_theme(&source.replace("round", "blob"), "bad-corners").is_err());
        assert!(
            parse_theme(
                &source.replace("\"stripes\": true", "\"stripes\": true, \"shadow\": 1"),
                "bad-style-field"
            )
            .is_err()
        );

        // Mixing keeps the Base theme's style choices.
        let mixed_base_plain = mix_palettes(&plain, &square, 0.5);
        assert_eq!(mixed_base_plain.corner_scale, 1.0);
        assert!(!mixed_base_plain.stripes);
        let mixed_base_square = mix_palettes(&square, &plain, 0.5);
        assert_eq!(mixed_base_square.corner_scale, 0.0);
        assert!(mixed_base_square.stripes);
    }

    #[test]
    fn theme_style_text_scale_parses_validates_exports_and_mixes() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Scale Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "textScale": 1.15 }
        }"##;
        let theme = parse_theme(source, "scale-test").expect("scaled theme");
        assert!((theme.text_scale - 1.15).abs() < 1e-6);
        assert!((theme.font_size(10.0) - 11.5).abs() < 1e-4);
        assert_eq!(theme.font_size(0.5), 1.0);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(json["style"]["corners"], "default");
        assert_eq!(json["style"]["textScale"].as_f64(), Some(1.15));
        assert!(json["style"].get("stripes").is_none());
        let reimported = parse_theme(&exported, "scale-test").expect("reimport scale");
        assert!((reimported.text_scale - 1.15).abs() < 1e-6);

        // Bounds are inclusive; an explicit 1.0 is the default and keeps the
        // canonical export free of a `style` object.
        assert!(parse_theme(&source.replace("1.15", "0.85"), "min-scale").is_ok());
        assert!(parse_theme(&source.replace("1.15", "1.2"), "max-scale").is_ok());
        let default_source = source.replace(
            "\"style\": { \"textScale\": 1.15 }",
            "\"style\": { \"textScale\": 1.0 }",
        );
        let default_theme = parse_theme(&default_source, "default-scale").expect("default scale");
        assert_eq!(default_theme.text_scale, 1.0);
        let default_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&default_theme)).expect("default json");
        assert!(default_json.get("style").is_none());

        // Out-of-range or non-numeric scales are rejected.
        for bad in ["0.84", "1.21", "-1", "\"1.1\"", "true"] {
            let bad_source = source.replace("1.15", bad);
            assert!(parse_theme(&bad_source, "bad-scale").is_err(), "{bad}");
        }

        // Mixing keeps the Base theme's text scale.
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-scale").expect("plain");
        assert_eq!(plain.text_scale, 1.0);
        // Default Mix parts blend the typography scale numerically; pinning
        // the sizes part selects the Base or Accent scale verbatim.
        let blended = mix_palettes(&theme, &plain, 0.5);
        assert!((blended.text_scale - 1.075).abs() < 1.0e-5);
        let pinned_base = mix_palettes_with_parts(
            &plain,
            &theme,
            0.5,
            MixParts {
                sizes: MixPartMode::Base,
                ..MixParts::default()
            },
        );
        assert_eq!(pinned_base.text_scale, 1.0);
        let pinned_accent = mix_palettes_with_parts(
            &plain,
            &theme,
            0.5,
            MixParts {
                sizes: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert!((pinned_accent.text_scale - 1.15).abs() < 1.0e-6);
    }

    #[test]
    fn theme_style_backdrop_gradient_parses_exports_and_mixes() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Backdrop Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "backdrop": "gradient" }
        }"##;
        let theme = parse_theme(source, "backdrop-test").expect("gradient backdrop");
        assert_eq!(theme.backdrop, Backdrop::Gradient);
        assert_eq!(theme.backdrop_end, mix(0x101820, 0xffaa44, 0.20));
        assert_ne!(theme.backdrop_end, theme.bg);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(json["style"]["backdrop"], "gradient");
        assert_eq!(json["style"]["corners"], "default");
        assert!(json["style"].get("stripes").is_none());
        assert!(json["style"].get("textScale").is_none());
        let reimported = parse_theme(&exported, "backdrop-test").expect("reimport backdrop");
        assert_eq!(reimported.backdrop, Backdrop::Gradient);
        assert_eq!(reimported.backdrop_end, theme.backdrop_end);

        // Explicit solid (and missing backdrop) are the default: a flat `bg`
        // backdrop and no `style` key in the canonical export.
        let solid_source = source.replace("gradient", "solid");
        let solid = parse_theme(&solid_source, "solid-backdrop").expect("solid backdrop");
        assert_eq!(solid.backdrop, Backdrop::Solid);
        assert_eq!(solid.backdrop_end, solid.bg);
        let solid_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&solid)).expect("solid json");
        assert!(solid_json.get("style").is_none());

        // Unknown names and non-string values are rejected.
        for bad in ["blob", "true", "\"radial\""] {
            let bad_source = source.replace("\"gradient\"", bad);
            assert!(parse_theme(&bad_source, "bad-backdrop").is_err(), "{bad}");
        }

        // Mixing keeps the Base theme's backdrop and its end color.
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-backdrop").expect("plain");
        let mixed_base_theme = mix_palettes(&theme, &plain, 0.5);
        assert_eq!(mixed_base_theme.backdrop, Backdrop::Gradient);
        assert_eq!(mixed_base_theme.backdrop_end, theme.backdrop_end);
        let mixed_base_plain = mix_palettes(&plain, &theme, 0.5);
        assert_eq!(mixed_base_plain.backdrop, Backdrop::Solid);
        assert_eq!(mixed_base_plain.backdrop_end, plain.bg);
    }

    #[test]
    fn mix_sizes_part_blends_or_pins_text_scale() {
        let theme_with_scale = |name: &str, scale: &str| {
            format!(
                r##"{{
                    "momsory": "theme", "version": 1, "name": "{name}", "mode": "dark",
                    "colors": {{ "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }},
                    "style": {{ "textScale": {scale} }}
                }}"##
            )
        };
        let base = parse_theme(&theme_with_scale("Base Scale", "0.9"), "base-scale").unwrap();
        let accent = parse_theme(&theme_with_scale("Accent Scale", "1.2"), "accent-scale").unwrap();

        // Default Mix part blends the two scales numerically with the ratio.
        let blended = mix_palettes(&base, &accent, 0.5);
        assert!((blended.text_scale - 1.05).abs() < 1.0e-5);
        let exported: serde_json::Value =
            serde_json::from_str(&theme_to_json(&blended)).expect("blend json");
        assert_eq!(exported["style"]["textScale"].as_f64(), Some(1.05));
        assert!(parse_theme(&theme_to_json(&blended), "blend-scale").is_ok());
        let full_accent = mix_palettes(&base, &accent, 1.0);
        assert!((full_accent.text_scale - 1.2).abs() < 1.0e-5);
        let full_base = mix_palettes(&base, &accent, 0.0);
        assert!((full_base.text_scale - 0.9).abs() < 1.0e-5);

        // Pinning the sizes part takes the chosen theme's scale verbatim.
        let pinned_base = mix_palettes_with_parts(
            &base,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Base,
                ..MixParts::default()
            },
        );
        assert!((pinned_base.text_scale - 0.9).abs() < 1.0e-6);
        assert!(pinned_base.tags.contains(&"parts"));
        assert!(
            pinned_base.about.contains("크기 Base"),
            "{}",
            pinned_base.about
        );
        let pinned_accent = mix_palettes_with_parts(
            &base,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert!((pinned_accent.text_scale - 1.2).abs() < 1.0e-6);
        assert!(
            pinned_accent.about.contains("크기 Accent"),
            "{}",
            pinned_accent.about
        );
        assert!(pinned_accent.about.chars().count() <= 160);

        // mode/set/summary cover the sizes part, and default stays all-blend.
        let mut parts = MixParts::default();
        assert_eq!(parts.mode("sizes"), MixPartMode::Blend);
        assert!(parts.is_all_blend());
        assert!(!parts.summary().contains("크기"));
        parts.set("sizes", MixPartMode::Accent);
        assert_eq!(parts.mode("sizes"), MixPartMode::Accent);
        assert!(!parts.is_all_blend());
        assert!(
            parts.summary().contains("크기 Accent"),
            "{}",
            parts.summary()
        );
    }

    #[test]
    fn theme_style_density_parses_scales_spacing_exports_and_mixes() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Density Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "density": "compact" }
        }"##;
        let theme = parse_theme(source, "density-test").expect("compact density");
        assert!((theme.density - 0.85).abs() < 1.0e-6);
        assert!((theme.space(10.0) - 8.5).abs() < 1.0e-4);
        assert_eq!(theme.space(0.0), 0.0);
        assert_eq!(theme.space(1000.0), 400.0);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(json["style"]["density"], "compact");
        assert_eq!(json["style"]["corners"], "default");
        assert!(json["style"].get("stripes").is_none());
        assert!(json["style"].get("textScale").is_none());
        assert!(json["style"].get("backdrop").is_none());
        let reimported = parse_theme(&exported, "density-test").expect("reimport density");
        assert!((reimported.density - 0.85).abs() < 1.0e-6);

        // Explicit default (and a missing density) is a flat 1.0 scale and
        // leaves the canonical export without a `style` object.
        let default_source = source.replace("\"density\": \"compact\"", "\"density\": \"default\"");
        let default_theme =
            parse_theme(&default_source, "density-default").expect("default density");
        assert_eq!(default_theme.density, 1.0);
        assert_eq!(default_theme.space(10.0), 10.0);
        let default_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&default_theme)).expect("default json");
        assert!(default_json.get("style").is_none());

        // Unknown names and non-string values are rejected.
        for bad in ["\"tight\"", "0.85", "true"] {
            let bad_source = source.replace("\"compact\"", bad);
            assert!(parse_theme(&bad_source, "bad-density").is_err(), "{bad}");
        }

        // Mixing keeps the Base theme's density.
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-density").expect("plain");
        let compact_base = mix_palettes(&theme, &plain, 0.5);
        assert!((compact_base.density - 0.85).abs() < 1.0e-6);
        let plain_base = mix_palettes(&plain, &theme, 0.5);
        assert_eq!(plain_base.density, 1.0);
    }

    #[test]
    fn theme_style_type_roles_scale_by_base_band_export_and_mix() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Roles Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "typeRoles": { "heading": 1.2, "body": 1.05, "caption": 0.9 } }
        }"##;
        let theme = parse_theme(source, "roles-test").expect("roles theme");
        assert!(!theme.type_roles.is_default());
        assert!((theme.type_roles.heading - 1.2).abs() < 1.0e-6);
        assert!((theme.type_roles.body - 1.05).abs() < 1.0e-6);
        assert!((theme.type_roles.caption - 0.9).abs() < 1.0e-6);
        // Heading band starts at 13.5, caption band ends at 10.5.
        assert!((theme.font_size(29.0) - 34.8).abs() < 1.0e-3);
        assert!((theme.font_size(13.5) - 16.2).abs() < 1.0e-3);
        assert!((theme.font_size(13.0) - 13.65).abs() < 1.0e-3);
        assert!((theme.font_size(11.0) - 11.55).abs() < 1.0e-3);
        assert!((theme.font_size(10.5) - 9.45).abs() < 1.0e-3);
        assert!((theme.font_size(9.5) - 8.55).abs() < 1.0e-3);
        assert_eq!(theme.font_size(0.5), 1.0);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("roles json");
        assert_eq!(json["style"]["typeRoles"]["heading"].as_f64(), Some(1.2));
        assert_eq!(json["style"]["typeRoles"]["body"].as_f64(), Some(1.05));
        assert_eq!(json["style"]["typeRoles"]["caption"].as_f64(), Some(0.9));
        let reimported = parse_theme(&exported, "roles-test").expect("reimport roles");
        assert!((reimported.font_size(29.0) - 34.8).abs() < 1.0e-3);

        // Role multipliers compose with the global textScale; omitted roles
        // are 1.0 and are absent from the canonical `typeRoles` object.
        let composed_source = r##"{
            "momsory": "theme", "version": 1, "name": "Composed", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "textScale": 1.1, "typeRoles": { "heading": 1.2 } }
        }"##;
        let composed = parse_theme(composed_source, "composed-roles").expect("composed roles");
        assert_eq!(composed.type_roles.body, 1.0);
        assert_eq!(composed.type_roles.caption, 1.0);
        assert!((composed.font_size(20.0) - 26.4).abs() < 1.0e-3);
        assert!((composed.font_size(12.0) - 13.2).abs() < 1.0e-3);
        assert!((composed.font_size(9.0) - 9.9).abs() < 1.0e-3);
        let composed_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&composed)).expect("composed json");
        let roles = composed_json["style"]["typeRoles"]
            .as_object()
            .expect("typeRoles object");
        assert_eq!(roles.len(), 1);
        assert_eq!(roles["heading"].as_f64(), Some(1.2));

        // Default roles leave the canonical export without `style`.
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain Roles", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-roles").expect("plain roles");
        assert_eq!(plain.type_roles, TypeRoles::default());
        assert_eq!(plain.font_size(10.0), 10.0);
        let plain_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&plain)).expect("plain json");
        assert!(plain_json.get("style").is_none());

        // Unknown role keys, out-of-range values and non-numbers are rejected.
        for bad in [
            source.replace("\"heading\": 1.2", "\"title\": 1.2"),
            source.replace("1.2", "0.79"),
            source.replace("1.2", "1.31"),
            source.replace("1.2", "\"1.2\""),
            source.replace("1.2", "true"),
        ] {
            assert!(parse_theme(&bad, "bad-roles").is_err(), "{bad}");
        }

        // The `sizes` Mix part blends per-role multipliers numerically with
        // the ratio, and Base/Accent pins pick that theme's roles verbatim.
        let accent_source = r##"{
            "momsory": "theme", "version": 1, "name": "Accent Roles", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "typeRoles": { "heading": 0.9, "body": 1.2, "caption": 0.8 } }
        }"##;
        let accent = parse_theme(accent_source, "accent-roles").expect("accent roles");
        let blended = mix_palettes(&theme, &accent, 0.5);
        assert!((blended.type_roles.heading - 1.05).abs() < 1.0e-5);
        assert!((blended.type_roles.body - 1.125).abs() < 1.0e-5);
        assert!((blended.type_roles.caption - 0.85).abs() < 1.0e-5);
        // 20 px heading: 20 * 1.0 textScale * 1.05 heading = 21.
        assert!((blended.font_size(20.0) - 21.0).abs() < 1.0e-3);
        let blended_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&blended)).expect("blended roles json");
        assert_eq!(
            blended_json["style"]["typeRoles"]["heading"].as_f64(),
            Some(1.05)
        );
        assert_eq!(
            blended_json["style"]["typeRoles"]["body"].as_f64(),
            Some(1.13)
        );
        assert_eq!(
            blended_json["style"]["typeRoles"]["caption"].as_f64(),
            Some(0.85)
        );

        let pinned_base = mix_palettes_with_parts(
            &theme,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Base,
                ..MixParts::default()
            },
        );
        assert_eq!(pinned_base.type_roles, theme.type_roles);
        let pinned_accent = mix_palettes_with_parts(
            &theme,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert_eq!(pinned_accent.type_roles, accent.type_roles);
        // Mixing with a plain (default-role) theme blends toward 1.0 too.
        let plain_blended = mix_palettes(&plain, &theme, 0.5);
        assert!((plain_blended.type_roles.heading - 1.1).abs() < 1.0e-5);
        assert!((plain_blended.type_roles.body - 1.025).abs() < 1.0e-5);
        assert!((plain_blended.type_roles.caption - 0.95).abs() < 1.0e-5);
    }

    #[test]
    fn theme_style_widget_scales_parse_validate_export_and_mix() {
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain Widgets", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-widgets").expect("plain theme");
        assert_eq!(plain.widget_scales, WidgetScales::default());
        assert!(plain.widget_scales.is_default());
        assert!((plain.widget_font_size(Widget::Sidebar, 12.0) - 12.0).abs() < 1.0e-6);
        let plain_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&plain)).expect("plain json");
        assert!(plain_json.get("style").is_none());

        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Widget Scales", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": {
                "textScale": 1.1,
                "typeRoles": { "caption": 1.2 },
                "widgetScales": { "sidebar": 1.15, "playlist": 0.9, "player": 1.05, "pages": 0.8 }
            }
        }"##;
        let theme = parse_theme(source, "widget-scales").expect("widget scales");
        assert_eq!(
            theme.widget_scales,
            WidgetScales {
                sidebar: 1.15,
                playlist: 0.9,
                player: 1.05,
                pages: 0.8,
            }
        );
        assert!(!theme.widget_scales.is_default());
        assert_eq!(theme.widget_scales.get(Widget::Sidebar), 1.15);
        assert_eq!(theme.widget_scales.get(Widget::Playlist), 0.9);
        assert_eq!(theme.widget_scales.get(Widget::Player), 1.05);
        assert_eq!(theme.widget_scales.get(Widget::Pages), 0.8);
        // Base 10 is in the caption role band (<= 10.5): 10 * 1.1 * 1.2 = 13.2
        // before the widget multiplier; sidebar 1.15 → 15.18, pages 0.8 → 10.56.
        assert!((theme.font_size(10.0) - 13.2).abs() < 1.0e-3);
        assert!((theme.widget_font_size(Widget::Sidebar, 10.0) - 15.18).abs() < 1.0e-3);
        assert!((theme.widget_font_size(Widget::Pages, 10.0) - 10.56).abs() < 1.0e-3);
        // Base 20 is in the body role band (default 1.0): 20 * 1.1 = 22;
        // playlist 0.9 → 19.8, player 1.05 → 23.1.
        assert!((theme.widget_font_size(Widget::Playlist, 20.0) - 19.8).abs() < 1.0e-3);
        assert!((theme.widget_font_size(Widget::Player, 20.0) - 23.1).abs() < 1.0e-3);
        // Chrome (`font_size`) never includes a widget multiplier.
        assert!((theme.font_size(20.0) - 22.0).abs() < 1.0e-3);

        // Export keeps only non-default widget keys, rounded to 2 decimals, and
        // round-trips through parse_theme.
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("exported json");
        let widgets = json["style"]["widgetScales"]
            .as_object()
            .expect("widgetScales object");
        assert_eq!(widgets.len(), 4);
        assert_eq!(widgets["sidebar"].as_f64(), Some(1.15));
        assert_eq!(widgets["playlist"].as_f64(), Some(0.9));
        assert_eq!(widgets["player"].as_f64(), Some(1.05));
        assert_eq!(widgets["pages"].as_f64(), Some(0.8));
        let reimported = parse_theme(&exported, "widget-scales").expect("reimport widgets");
        assert_eq!(reimported.widget_scales, theme.widget_scales);
        let only_sidebar_source = r##"{
            "momsory": "theme", "version": 1, "name": "Only Sidebar", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "widgetScales": { "sidebar": 1.1 } }
        }"##;
        let only_sidebar = parse_theme(only_sidebar_source, "only-sidebar").expect("only sidebar");
        assert_eq!(
            only_sidebar.widget_scales,
            WidgetScales {
                sidebar: 1.1,
                ..WidgetScales::default()
            }
        );
        let only_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&only_sidebar)).expect("only sidebar json");
        let only_widgets = only_json["style"]["widgetScales"]
            .as_object()
            .expect("only sidebar object");
        assert_eq!(only_widgets.len(), 1);
        assert_eq!(only_widgets["sidebar"].as_f64(), Some(1.1));
        assert!(only_json["style"].get("typeRoles").is_none());
        assert!(only_json["style"].get("textScale").is_none());

        // Invalid shapes and bounds are rejected with the widget key name.
        for (bad, needle) in [
            (
                source.replace("\"pages\": 0.8", "\"header\": 0.8"),
                "header",
            ),
            (
                source.replace("\"sidebar\": 1.15", "\"sidebar\": 0.79"),
                "widgetScales.sidebar",
            ),
            (
                source.replace("\"sidebar\": 1.15", "\"sidebar\": 1.31"),
                "widgetScales.sidebar",
            ),
            (
                source.replace("\"playlist\": 0.9", "\"playlist\": 1.4"),
                "widgetScales.playlist",
            ),
            (
                source.replace("\"player\": 1.05", "\"player\": \"1.05\""),
                "invalid type",
            ),
            (
                source.replace("\"pages\": 0.8", "\"pages\": true"),
                "invalid type",
            ),
            (
                source.replace(
                    "{ \"sidebar\": 1.15, \"playlist\": 0.9, \"player\": 1.05, \"pages\": 0.8 }",
                    "\"1.0\"",
                ),
                "invalid type",
            ),
        ] {
            let error = parse_theme(&bad, "bad-widgets").expect_err(&bad);
            assert!(error.contains(needle), "{needle}: {error}");
        }

        // The `sizes` Mix part blends widget scales numerically and Base/Accent
        // pins pick that theme's scales verbatim.
        let accent_source = r##"{
            "momsory": "theme", "version": 1, "name": "Accent Widgets", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "widgetScales": { "sidebar": 0.85, "playlist": 1.25, "player": 0.9, "pages": 1.2 } }
        }"##;
        let accent = parse_theme(accent_source, "accent-widgets").expect("accent widgets");
        let blended = mix_palettes(&theme, &accent, 0.5);
        assert!((blended.widget_scales.sidebar - 1.0).abs() < 1.0e-5);
        assert!((blended.widget_scales.playlist - 1.075).abs() < 1.0e-5);
        assert!((blended.widget_scales.player - 0.975).abs() < 1.0e-5);
        assert!((blended.widget_scales.pages - 1.0).abs() < 1.0e-5);
        let blended_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&blended)).expect("blended widgets json");
        assert_eq!(
            blended_json["style"]["widgetScales"]["playlist"].as_f64(),
            Some(1.08)
        );
        // Blending with a plain theme moves toward 1.0.
        let plain_blended = mix_palettes(&plain, &theme, 0.5);
        assert!((plain_blended.widget_scales.sidebar - 1.075).abs() < 1.0e-5);
        assert!((plain_blended.widget_scales.playlist - 0.95).abs() < 1.0e-5);
        assert!((plain_blended.widget_scales.player - 1.025).abs() < 1.0e-5);
        assert!((plain_blended.widget_scales.pages - 0.9).abs() < 1.0e-5);
        let pinned_base = mix_palettes_with_parts(
            &theme,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Base,
                ..MixParts::default()
            },
        );
        assert_eq!(pinned_base.widget_scales, theme.widget_scales);
        let pinned_accent = mix_palettes_with_parts(
            &theme,
            &accent,
            0.5,
            MixParts {
                sizes: MixPartMode::Accent,
                ..MixParts::default()
            },
        );
        assert_eq!(pinned_accent.widget_scales, accent.widget_scales);
    }

    #[test]
    fn theme_style_motion_parses_exports_and_mixes() {
        let source = r##"{
            "momsory": "theme", "version": 1, "name": "Motion Test", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" },
            "style": { "motion": "reduced" }
        }"##;
        let theme = parse_theme(source, "motion-test").expect("reduced motion");
        assert_eq!(theme.motion, Motion::Reduced);
        let exported = theme_to_json(&theme);
        let json: serde_json::Value = serde_json::from_str(&exported).expect("json");
        assert_eq!(json["style"]["motion"], "reduced");
        assert_eq!(json["style"]["corners"], "default");
        assert!(json["style"].get("density").is_none());
        let reimported = parse_theme(&exported, "motion-test").expect("reimport motion");
        assert_eq!(reimported.motion, Motion::Reduced);

        // Full (and missing) motion is the default and emits no `style`.
        let full = parse_theme(&source.replace("reduced", "full"), "full-motion").expect("full");
        assert_eq!(full.motion, Motion::Full);
        let full_json: serde_json::Value =
            serde_json::from_str(&theme_to_json(&full)).expect("full json");
        assert!(full_json.get("style").is_none());

        // Unknown names and non-strings are rejected.
        for bad in ["\"fast\"", "true", "1"] {
            assert!(
                parse_theme(&source.replace("\"reduced\"", bad), "bad-motion").is_err(),
                "{bad}"
            );
        }

        // Mixing keeps the Base theme's motion style.
        let plain_source = r##"{
            "momsory": "theme", "version": 1, "name": "Plain", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        }"##;
        let plain = parse_theme(plain_source, "plain-motion").expect("plain");
        let reduced_base = mix_palettes(&theme, &plain, 0.5);
        assert_eq!(reduced_base.motion, Motion::Reduced);
        let plain_base = mix_palettes(&plain, &theme, 0.5);
        assert_eq!(plain_base.motion, Motion::Full);
    }
}
