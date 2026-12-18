//! Built-in skins embedded at compile time from `skins/<id>/`.

pub const CLASSIC_DEMO_ID: &str = "classic-demo";
pub const CLASSIC_DEMO_JSON: &str = include_str!("../../../skins/classic-demo/skin.json");

pub const ODYSSEY_ID: &str = "odyssey";
pub const ODYSSEY_JSON: &str = include_str!("../../../skins/odyssey/skin.json");

pub fn classic_demo_assets() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "assets/card-bg.svg",
            include_str!("../../../skins/classic-demo/assets/card-bg.svg"),
        ),
        (
            "assets/btn-prev.svg",
            include_str!("../../../skins/classic-demo/assets/btn-prev.svg"),
        ),
        (
            "assets/btn-next.svg",
            include_str!("../../../skins/classic-demo/assets/btn-next.svg"),
        ),
        (
            "assets/btn-stop.svg",
            include_str!("../../../skins/classic-demo/assets/btn-stop.svg"),
        ),
        (
            "assets/btn-play.svg",
            include_str!("../../../skins/classic-demo/assets/btn-play.svg"),
        ),
        (
            "assets/btn-pause.svg",
            include_str!("../../../skins/classic-demo/assets/btn-pause.svg"),
        ),
        (
            "assets/btn-shuffle.svg",
            include_str!("../../../skins/classic-demo/assets/btn-shuffle.svg"),
        ),
        (
            "assets/btn-shuffle-active.svg",
            include_str!("../../../skins/classic-demo/assets/btn-shuffle-active.svg"),
        ),
        (
            "assets/btn-repeat.svg",
            include_str!("../../../skins/classic-demo/assets/btn-repeat.svg"),
        ),
        (
            "assets/btn-repeat-active.svg",
            include_str!("../../../skins/classic-demo/assets/btn-repeat-active.svg"),
        ),
        (
            "assets/btn-eq.svg",
            include_str!("../../../skins/classic-demo/assets/btn-eq.svg"),
        ),
        (
            "assets/btn-eq-active.svg",
            include_str!("../../../skins/classic-demo/assets/btn-eq-active.svg"),
        ),
        (
            "assets/btn-rg.svg",
            include_str!("../../../skins/classic-demo/assets/btn-rg.svg"),
        ),
        (
            "assets/btn-rg-active.svg",
            include_str!("../../../skins/classic-demo/assets/btn-rg-active.svg"),
        ),
        (
            "assets/btn-mute.svg",
            include_str!("../../../skins/classic-demo/assets/btn-mute.svg"),
        ),
        (
            "assets/topbar-library.svg",
            include_str!("../../../skins/classic-demo/assets/topbar-library.svg"),
        ),
        (
            "assets/topbar-playlist.svg",
            include_str!("../../../skins/classic-demo/assets/topbar-playlist.svg"),
        ),
        (
            "assets/topbar-layout.svg",
            include_str!("../../../skins/classic-demo/assets/topbar-layout.svg"),
        ),
        (
            "assets/topbar-minimize.svg",
            include_str!("../../../skins/classic-demo/assets/topbar-minimize.svg"),
        ),
        (
            "assets/topbar-close.svg",
            include_str!("../../../skins/classic-demo/assets/topbar-close.svg"),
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
