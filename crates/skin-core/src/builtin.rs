//! Built-in skins embedded at compile time from `skins/<id>/`.

pub const CLASSIC_DEMO_ID: &str = "classic-demo";
pub const CLASSIC_DEMO_JSON: &str = include_str!("../../../skins/classic-demo/skin.json");

pub const ODYSSEY_ID: &str = "odyssey";
pub const ODYSSEY_JSON: &str = include_str!("../../../skins/odyssey/skin.json");

pub fn classic_demo_assets() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "assets/bg.svg",
            include_str!("../../../skins/classic-demo/assets/bg.svg"),
        ),
        (
            "assets/play.svg",
            include_str!("../../../skins/classic-demo/assets/play.svg"),
        ),
        (
            "assets/pause.svg",
            include_str!("../../../skins/classic-demo/assets/pause.svg"),
        ),
        (
            "assets/prev.svg",
            include_str!("../../../skins/classic-demo/assets/prev.svg"),
        ),
        (
            "assets/next.svg",
            include_str!("../../../skins/classic-demo/assets/next.svg"),
        ),
        (
            "assets/stop.svg",
            include_str!("../../../skins/classic-demo/assets/stop.svg"),
        ),
        (
            "assets/signal-bars.svg",
            include_str!("../../../skins/classic-demo/assets/signal-bars.svg"),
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

/// Assets for one built-in skin id.
pub fn builtin_assets(id: &str) -> Vec<(&'static str, &'static str)> {
    match id {
        CLASSIC_DEMO_ID => classic_demo_assets(),
        ODYSSEY_ID => odyssey_assets(),
        _ => Vec::new(),
    }
}

/// (id, skin.json source) for every skin embedded in the application.
pub fn builtin_skins() -> Vec<(&'static str, &'static str)> {
    vec![
        (CLASSIC_DEMO_ID, CLASSIC_DEMO_JSON),
        (ODYSSEY_ID, ODYSSEY_JSON),
    ]
}
