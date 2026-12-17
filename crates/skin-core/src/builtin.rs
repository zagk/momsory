//! Built-in demo skin, embedded at compile time from `skins/classic-demo/`.

pub const CLASSIC_DEMO_ID: &str = "classic-demo";
pub const CLASSIC_DEMO_JSON: &str = include_str!("../../../skins/classic-demo/skin.json");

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

/// (id, skin.json source) for every skin embedded in the application.
pub fn builtin_skins() -> Vec<(&'static str, &'static str)> {
    vec![(CLASSIC_DEMO_ID, CLASSIC_DEMO_JSON)]
}
