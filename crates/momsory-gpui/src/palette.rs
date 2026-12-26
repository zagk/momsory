//! Prototype theme market: the same idea as Glint's theme files (one small
//! declarative description, applied live, easy to try on and take off).
//!
//! In the final app these palettes will come from JSON files fetched from a
//! GitHub Pages gallery (`momsory-themes`) and cached locally; here they are
//! embedded so the native GPUI prototype can prove live theme switching.

use gpui_kit::component::Theme;
use gpui_kit::{App, Hsla, rgb};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub author: &'static str,
    pub about: &'static str,
    pub tags: &'static [&'static str],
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

pub const THEMES: &[Palette] = &[
    Palette {
        id: "midnight-studio",
        name: "Midnight Studio",
        author: "momsory",
        about: "기본 Modern 다크 — 차분한 네이비 패널과 앰버 하이라이트.",
        tags: &["dark", "modern", "amber"],
        bg: 0x0c1117,
        panel: 0x121820,
        panel_alt: 0x17202a,
        border: 0x222d3a,
        border_soft: 0x1a222c,
        text: 0xe9eef5,
        muted: 0x8795a7,
        dim: 0x5c6a7b,
        accent: 0xffa42b,
        accent_alt: 0xff6a00,
        control: 0x17202a,
        on_control: 0xe9eef5,
        cover_bg: 0x16202b,
        glow: 0xff7a18,
    },
    Palette {
        id: "odyssey-paper",
        name: "Odyssey Paper",
        author: "momsory",
        about: "1970s 신시사이저 카탈로그 — 크림빛 종이와 번트 오렌지.",
        tags: &["light", "cream", "retro"],
        bg: 0x1f1a17,
        panel: 0xece6da,
        panel_alt: 0xf6f1e6,
        border: 0x3d342e,
        border_soft: 0xcfc5b4,
        text: 0x2b2523,
        muted: 0x7d6f5f,
        dim: 0x8f8272,
        accent: 0xd8692c,
        accent_alt: 0xc8392b,
        control: 0x2c2521,
        on_control: 0xfff4dc,
        cover_bg: 0x2b2523,
        glow: 0xd8692c,
    },
    Palette {
        id: "matcha-grove",
        name: "Matcha Grove",
        author: "community draft",
        about: "Everforest 계열 — 이끼 낀 숲의 초록과 따뜻한 황토.",
        tags: &["dark", "forest", "calm"],
        bg: 0x161d18,
        panel: 0x222b24,
        panel_alt: 0x2a352c,
        border: 0x3a493d,
        border_soft: 0x2c372f,
        text: 0xe5ead7,
        muted: 0xa7b69a,
        dim: 0x7b8a76,
        accent: 0xa7c080,
        accent_alt: 0xd8a657,
        control: 0x2b372e,
        on_control: 0xe5ead7,
        cover_bg: 0x1c261f,
        glow: 0x83c092,
    },
    Palette {
        id: "neon-harbor",
        name: "Neon Harbor",
        author: "community draft",
        about: "자정의 항구 — 보랏빛 패널 위로 핑크와 시안 네온.",
        tags: &["dark", "neon", "synth"],
        bg: 0x0d0819,
        panel: 0x191030,
        panel_alt: 0x221645,
        border: 0x39276a,
        border_soft: 0x2a1c54,
        text: 0xf3e9ff,
        muted: 0xb69fe0,
        dim: 0x7e6aa8,
        accent: 0xff6ad5,
        accent_alt: 0x36f9f6,
        control: 0x23184a,
        on_control: 0xf6ecff,
        cover_bg: 0x1a1136,
        glow: 0x7b5cff,
    },
    Palette {
        id: "ember-slate",
        name: "Ember Slate",
        author: "community draft",
        about: "Dracula 계열 — 잿빛 슬레이트와 라일락 포인트.",
        tags: &["dark", "purple", "editor"],
        bg: 0x15161d,
        panel: 0x21222c,
        panel_alt: 0x2a2b38,
        border: 0x3b3d52,
        border_soft: 0x2d2f3d,
        text: 0xf8f8f2,
        muted: 0xb0b2c4,
        dim: 0x72748c,
        accent: 0xff79c6,
        accent_alt: 0xbd93f9,
        control: 0x282a36,
        on_control: 0xf8f8f2,
        cover_bg: 0x1c1d27,
        glow: 0xbd93f9,
    },
];

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

pub fn default_theme() -> &'static Palette {
    &THEMES[0]
}

/// Pushes the theme into gpui-kit's own semantic colors so its buttons, inputs
/// and sliders follow the active market theme too.
pub fn apply_to_gpui_kit(cx: &mut App, palette: &Palette) {
    Theme::update(cx, |theme| {
        let colors = &mut theme.colors;
        colors.background = color(palette.bg);
        colors.foreground = color(palette.text);
        colors.border = color(palette.border);
        colors.input = color(palette.control);
        colors.muted = color(palette.panel_alt);
        colors.muted_foreground = color(palette.muted);
        colors.input = color(palette.panel_alt);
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
