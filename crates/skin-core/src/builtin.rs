//! Built-in skins embedded at compile time from `skins/<id>/`.

pub const MODERN_TEMPLATE_ID: &str = "modern";
pub const MODERN_TEMPLATE_JSON: &str = include_str!("../../../skins/modern/skin.json");

pub const ODYSSEY_ID: &str = "odyssey";
pub const ODYSSEY_JSON: &str = include_str!("../../../skins/odyssey/skin.json");

pub fn modern_template_assets() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "assets/card-bg.svg",
            include_str!("../../../skins/modern/assets/card-bg.svg"),
        ),
        (
            "assets/btn-prev.svg",
            include_str!("../../../skins/modern/assets/btn-prev.svg"),
        ),
        (
            "assets/btn-next.svg",
            include_str!("../../../skins/modern/assets/btn-next.svg"),
        ),
        (
            "assets/btn-stop.svg",
            include_str!("../../../skins/modern/assets/btn-stop.svg"),
        ),
        (
            "assets/btn-play.svg",
            include_str!("../../../skins/modern/assets/btn-play.svg"),
        ),
        (
            "assets/btn-pause.svg",
            include_str!("../../../skins/modern/assets/btn-pause.svg"),
        ),
        (
            "assets/btn-shuffle.svg",
            include_str!("../../../skins/modern/assets/btn-shuffle.svg"),
        ),
        (
            "assets/btn-shuffle-active.svg",
            include_str!("../../../skins/modern/assets/btn-shuffle-active.svg"),
        ),
        (
            "assets/btn-repeat.svg",
            include_str!("../../../skins/modern/assets/btn-repeat.svg"),
        ),
        (
            "assets/btn-repeat-active.svg",
            include_str!("../../../skins/modern/assets/btn-repeat-active.svg"),
        ),
        (
            "assets/btn-eq.svg",
            include_str!("../../../skins/modern/assets/btn-eq.svg"),
        ),
        (
            "assets/btn-eq-active.svg",
            include_str!("../../../skins/modern/assets/btn-eq-active.svg"),
        ),
        (
            "assets/btn-rg.svg",
            include_str!("../../../skins/modern/assets/btn-rg.svg"),
        ),
        (
            "assets/btn-rg-active.svg",
            include_str!("../../../skins/modern/assets/btn-rg-active.svg"),
        ),
        (
            "assets/btn-mute.svg",
            include_str!("../../../skins/modern/assets/btn-mute.svg"),
        ),
        (
            "assets/topbar-library.svg",
            include_str!("../../../skins/modern/assets/topbar-library.svg"),
        ),
        (
            "assets/topbar-playlist.svg",
            include_str!("../../../skins/modern/assets/topbar-playlist.svg"),
        ),
        (
            "assets/topbar-layout.svg",
            include_str!("../../../skins/modern/assets/topbar-layout.svg"),
        ),
        (
            "assets/topbar-options.svg",
            include_str!("../../../skins/modern/assets/topbar-options.svg"),
        ),
        (
            "assets/topbar-minimize.svg",
            include_str!("../../../skins/modern/assets/topbar-minimize.svg"),
        ),
        (
            "assets/topbar-close.svg",
            include_str!("../../../skins/modern/assets/topbar-close.svg"),
        ),
        (
            "assets/badge-bg.svg",
            include_str!("../../../skins/modern/assets/badge-bg.svg"),
        ),
    ]
}

pub fn odyssey_assets() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "assets/panel-bg.svg",
            include_str!("../../../skins/odyssey/assets/panel-bg.svg"),
        ),
        (
            "assets/module.svg",
            include_str!("../../../skins/odyssey/assets/module.svg"),
        ),
        (
            "assets/faders.svg",
            include_str!("../../../skins/odyssey/assets/faders.svg"),
        ),
        (
            "assets/brand.svg",
            include_str!("../../../skins/odyssey/assets/brand.svg"),
        ),
        (
            "assets/badge.svg",
            include_str!("../../../skins/odyssey/assets/badge.svg"),
        ),
        (
            "assets/play.svg",
            include_str!("../../../skins/odyssey/assets/play.svg"),
        ),
        (
            "assets/pause.svg",
            include_str!("../../../skins/odyssey/assets/pause.svg"),
        ),
        (
            "assets/prev.svg",
            include_str!("../../../skins/odyssey/assets/prev.svg"),
        ),
        (
            "assets/next.svg",
            include_str!("../../../skins/odyssey/assets/next.svg"),
        ),
        (
            "assets/stop.svg",
            include_str!("../../../skins/odyssey/assets/stop.svg"),
        ),
        (
            "assets/shuffle.svg",
            include_str!("../../../skins/odyssey/assets/shuffle.svg"),
        ),
        (
            "assets/repeat.svg",
            include_str!("../../../skins/odyssey/assets/repeat.svg"),
        ),
        (
            "assets/eq.svg",
            include_str!("../../../skins/odyssey/assets/eq.svg"),
        ),
        (
            "assets/panel-library.svg",
            include_str!("../../../skins/odyssey/assets/panel-library.svg"),
        ),
        (
            "assets/panel-playlist.svg",
            include_str!("../../../skins/odyssey/assets/panel-playlist.svg"),
        ),
        (
            "assets/panel-layout.svg",
            include_str!("../../../skins/odyssey/assets/panel-layout.svg"),
        ),
    ]
}

/// Assets for one built-in skin or template id.
pub fn builtin_assets(id: &str) -> Vec<(&'static str, &'static str)> {
    match id {
        MODERN_TEMPLATE_ID => modern_template_assets(),
        ODYSSEY_ID => odyssey_assets(),
        _ => Vec::new(),
    }
}

/// (id, skin.json source) for every selectable built-in skin.
pub fn builtin_skins() -> Vec<(&'static str, &'static str)> {
    vec![(ODYSSEY_ID, ODYSSEY_JSON)]
}

/// Hidden built-in template(s) used by the Skin Maker (not listed as skins):
/// the declarative Modern layout opened as "Modern Copy" when editing default.
pub fn builtin_templates() -> Vec<(&'static str, &'static str)> {
    vec![(MODERN_TEMPLATE_ID, MODERN_TEMPLATE_JSON)]
}

/// Every embedded skin source: selectable built-ins followed by hidden templates.
pub fn all_builtins() -> Vec<(&'static str, &'static str)> {
    builtin_skins()
        .into_iter()
        .chain(builtin_templates())
        .collect()
}
