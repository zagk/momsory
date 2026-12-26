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
    colors: ThemeColorsFile,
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

fn is_kebab_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

fn parse_theme(source: &str, id_hint: &str) -> Result<Palette, String> {
    let file: ThemeFile = serde_json::from_str(source).map_err(|error| error.to_string())?;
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
        if tag.is_empty() || tag.chars().count() > 16 || tag.starts_with("http") {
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

    let tags: Vec<&'static str> = file.tags.iter().map(|tag| leak(tag.clone())).collect();
    Ok(Palette {
        id: leak(id_hint.to_string()),
        name: leak(name.to_string()),
        author: leak(file.author.trim().to_string()),
        about: leak(file.about.trim().to_string()),
        tags: Box::leak(tags.into_boxed_slice()),
        mode,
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
    })
}

/// Loads the embedded themes followed by `<user_dir>/*.json` (sorted, invalid
/// files reported as warnings and skipped). The first theme is the default.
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
    }
    library
}

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

/// Pushes the theme into gpui-kit's own semantic colors so its buttons, inputs
/// and sliders follow the active market theme too.
pub fn apply_to_gpui_kit(cx: &mut App, palette: &Palette) {
    Theme::update(cx, |theme| {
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
    }
}
