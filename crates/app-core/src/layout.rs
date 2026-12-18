//! Declarative in-window panel layout (library / player / playlist).
//!
//! The UI draws a small row/column tree instead of the old fixed CSS grid.
//! Leaves name one panel and can be hidden; split nodes hold one size per
//! child (`"fill"` takes the remaining space, `"auto"` keeps intrinsic size,
//! a number is a pixel size). The layout lives in `settings.json` with a
//! version field; settings written before layouts existed migrate from the
//! legacy `libraryWidth` / `libraryHidden` / `playlistHidden` fields.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{clamp_library_width, MAX_LIBRARY_WIDTH, MIN_LIBRARY_WIDTH};

/// Version of the persisted layout tree. Older/unknown versions fall back to
/// the legacy default layout during load.
pub const LAYOUT_VERSION: u32 = 1;
pub const LAYOUT_PRESET_DEFAULT: &str = "default";
pub const LAYOUT_PRESET_PLAYER_TOP: &str = "player-top";
pub const LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT: &str = "player-top-library-right";
pub const LAYOUT_PRESET_PLAYER_BOTTOM: &str = "player-bottom";
pub const LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT: &str = "player-bottom-library-right";
pub const LAYOUT_PRESET_LIBRARY_RIGHT: &str = "library-right";
pub const LAYOUT_PRESET_CUSTOM: &str = "custom";
/// Smallest persisted player pane height (px); content can still force more.
pub const MIN_PLAYER_HEIGHT: f32 = 140.0;
/// Smallest persisted playlist pane height (px) when it has a numeric size.
pub const MIN_PLAYLIST_HEIGHT: f32 = 120.0;
/// Generic pixel-size limits for any other pane size.
pub const MIN_PANEL_SIZE: f32 = 40.0;
pub const MAX_PANEL_SIZE: f32 = 4000.0;
/// Maximum nesting depth accepted from disk / the UI.
const MAX_LAYOUT_DEPTH: usize = 8;

/// One of the three top-level panels in the single-window layout.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PanelId {
    Library,
    Player,
    Playlist,
}

impl PanelId {
    pub fn key(self) -> &'static str {
        match self {
            PanelId::Library => "library",
            PanelId::Player => "player",
            PanelId::Playlist => "playlist",
        }
    }
}

/// Main axis of a split container.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LayoutDirection {
    Row,
    Column,
}

/// How one child of a split is sized: pixels, intrinsic size, or remaining space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayoutSize {
    Fill,
    Auto,
    Px(f32),
}

impl Serialize for LayoutSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LayoutSize::Fill => serializer.serialize_str("fill"),
            LayoutSize::Auto => serializer.serialize_str("auto"),
            LayoutSize::Px(px) => serializer.serialize_f32(*px),
        }
    }
}

impl<'de> Deserialize<'de> for LayoutSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SizeVisitor;
        impl<'de> Visitor<'de> for SizeVisitor {
            type Value = LayoutSize;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("\"fill\", \"auto\" or a pixel number")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "fill" => Ok(LayoutSize::Fill),
                    "auto" => Ok(LayoutSize::Auto),
                    other => Err(E::custom(format!("unknown layout size: {other}"))),
                }
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(LayoutSize::Px(value as f32))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LayoutSize::Px(value as f32))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LayoutSize::Px(value as f32))
            }
        }
        deserializer.deserialize_any(SizeVisitor)
    }
}

/// Layout tree node: a panel leaf or a directional split.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LayoutNode {
    Panel {
        panel: PanelId,
        #[serde(default)]
        hidden: bool,
    },
    Split {
        direction: LayoutDirection,
        sizes: Vec<LayoutSize>,
        children: Vec<LayoutNode>,
    },
}

/// Persisted layout: versioned tree plus the last applied preset id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LayoutConfig {
    pub version: u32,
    pub preset: String,
    pub root: LayoutNode,
}

fn default_root(
    library_width: f32,
    library_hidden: bool,
    playlist_hidden: bool,
) -> LayoutNode {
    LayoutNode::Split {
        direction: LayoutDirection::Row,
        sizes: vec![
            LayoutSize::Px(clamp_library_width(library_width)),
            LayoutSize::Fill,
        ],
        children: vec![
            LayoutNode::Panel {
                panel: PanelId::Library,
                hidden: library_hidden,
            },
            LayoutNode::Split {
                direction: LayoutDirection::Column,
                sizes: vec![LayoutSize::Auto, LayoutSize::Fill],
                children: vec![
                    LayoutNode::Panel {
                        panel: PanelId::Player,
                        hidden: false,
                    },
                    LayoutNode::Panel {
                        panel: PanelId::Playlist,
                        hidden: playlist_hidden,
                    },
                ],
            },
        ],
    }
}

fn panel_hidden_in(node: &LayoutNode, panel: PanelId) -> Option<bool> {
    match node {
        LayoutNode::Panel {
            panel: current,
            hidden,
        } => (*current == panel).then_some(*hidden),
        LayoutNode::Split { children, .. } => children
            .iter()
            .find_map(|child| panel_hidden_in(child, panel)),
    }
}

fn panel_spec_in(node: &LayoutNode, panel: PanelId) -> Option<LayoutSize> {
    match node {
        LayoutNode::Panel { .. } => None,
        LayoutNode::Split {
            sizes, children, ..
        } => {
            for (index, child) in children.iter().enumerate() {
                match child {
                    LayoutNode::Panel {
                        panel: current, ..
                    } if *current == panel => return sizes.get(index).copied(),
                    LayoutNode::Panel { .. } => {}
                    LayoutNode::Split { .. } => {
                        if let Some(size) = panel_spec_in(child, panel) {
                            return Some(size);
                        }
                    }
                }
            }
            None
        }
    }
}

fn set_panel_hidden_in(node: &mut LayoutNode, panel: PanelId, hidden: bool) -> bool {
    match node {
        LayoutNode::Panel {
            panel: current,
            hidden: current_hidden,
        } if *current == panel => {
            if *current_hidden != hidden {
                *current_hidden = hidden;
                true
            } else {
                false
            }
        }
        LayoutNode::Panel { .. } => false,
        LayoutNode::Split { children, .. } => {
            let mut changed = false;
            for child in children {
                if set_panel_hidden_in(child, panel, hidden) {
                    changed = true;
                }
            }
            changed
        }
    }
}

fn set_panel_size_in(node: &mut LayoutNode, panel: PanelId, size: LayoutSize) -> bool {
    // Fill slots can only be moved by replacing the tree; setting a leaf to
    // Fill would add a second fill to its split.
    if matches!(size, LayoutSize::Fill) {
        return false;
    }
    match node {
        LayoutNode::Panel { .. } => false,
        LayoutNode::Split {
            sizes, children, ..
        } => {
            let mut changed = false;
            for (index, child) in children.iter_mut().enumerate() {
                match child {
                    LayoutNode::Panel {
                        panel: current, ..
                    } if *current == panel => {
                        if let Some(slot) = sizes.get_mut(index) {
                            // Never overwrite the split's only fill slot: the tree
                            // must keep exactly one "fill" child per split.
                            if *slot != LayoutSize::Fill && *slot != size {
                                *slot = size;
                                changed = true;
                            }
                        }
                    }
                    LayoutNode::Panel { .. } => {}
                    LayoutNode::Split { .. } => {
                        if set_panel_size_in(child, panel, size) {
                            changed = true;
                        }
                    }
                }
            }
            changed
        }
    }
}

fn normalize_node(
    node: &mut LayoutNode,
    seen: &mut [bool; 3],
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_LAYOUT_DEPTH {
        return Err("레이아웃 트리가 너무 깊습니다".to_string());
    }
    match node {
        LayoutNode::Panel { panel, .. } => {
            let index = match panel {
                PanelId::Library => 0,
                PanelId::Player => 1,
                PanelId::Playlist => 2,
            };
            if seen[index] {
                return Err(format!(
                    "레이아웃에 같은 패널이 두 번 있습니다: {}",
                    panel.key()
                ));
            }
            seen[index] = true;
            Ok(())
        }
        LayoutNode::Split {
            direction,
            sizes,
            children,
        } => {
            if children.len() < 2 || children.len() > 8 {
                return Err("분할은 2개 이상 8개 이하의 패널이 필요합니다".to_string());
            }
            if sizes.len() != children.len() {
                return Err("분할 크기 개수가 패널 개수와 다릅니다".to_string());
            }
            let fills = sizes
                .iter()
                .filter(|size| matches!(size, LayoutSize::Fill))
                .count();
            if fills != 1 {
                return Err("분할마다 채움(fill) 패널이 정확히 하나여야 합니다".to_string());
            }
            let dir = *direction;
            for (size, child) in sizes.iter_mut().zip(children.iter_mut()) {
                if let LayoutSize::Px(px) = size {
                    if !px.is_finite() {
                        return Err("패널 크기가 올바르지 않습니다".to_string());
                    }
                    let (min, max) = match (&*child, dir) {
                        (
                            LayoutNode::Panel {
                                panel: PanelId::Library,
                                ..
                            },
                            LayoutDirection::Row,
                        ) => (MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH),
                        (
                            LayoutNode::Panel {
                                panel: PanelId::Player,
                                ..
                            },
                            LayoutDirection::Column,
                        ) => (MIN_PLAYER_HEIGHT, MAX_PANEL_SIZE),
                        (
                            LayoutNode::Panel {
                                panel: PanelId::Playlist,
                                ..
                            },
                            LayoutDirection::Column,
                        ) => (MIN_PLAYLIST_HEIGHT, MAX_PANEL_SIZE),
                        _ => (MIN_PANEL_SIZE, MAX_PANEL_SIZE),
                    };
                    *px = px.clamp(min, max);
                }
                normalize_node(child, seen, depth + 1)?;
            }
            Ok(())
        }
    }
}

impl LayoutConfig {
    /// Default layout written when no versioned layout exists yet: library on
    /// the left, player above the playlist on the right.
    pub fn default_layout(
        library_width: f32,
        library_hidden: bool,
        playlist_hidden: bool,
    ) -> Self {
        Self {
            version: LAYOUT_VERSION,
            preset: LAYOUT_PRESET_DEFAULT.to_string(),
            root: default_root(library_width, library_hidden, playlist_hidden),
        }
    }

    /// Validates the tree (exactly one of each panel, >= 2 children per split,
    /// sizes matching children, exactly one fill per split) and clamps sizes.
    pub fn normalized(mut self) -> Result<Self, String> {
        if self.version != LAYOUT_VERSION {
            return Err(format!(
                "지원하지 않는 레이아웃 버전입니다: {}",
                self.version
            ));
        }
        let mut seen = [false; 3];
        normalize_node(&mut self.root, &mut seen, 0)?;
        if !seen.iter().all(|found| *found) {
            return Err(
                "레이아웃에 라이브러리·플레이어·재생목록 패널이 모두 필요합니다".to_string(),
            );
        }
        self.preset = match self.preset.as_str() {
            LAYOUT_PRESET_DEFAULT
            | LAYOUT_PRESET_PLAYER_TOP
            | LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT
            | LAYOUT_PRESET_PLAYER_BOTTOM
            | LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT
            | LAYOUT_PRESET_LIBRARY_RIGHT
            | LAYOUT_PRESET_CUSTOM => self.preset,
            _ => LAYOUT_PRESET_CUSTOM.to_string(),
        };
        Ok(self)
    }

    pub fn panel_hidden(&self, panel: PanelId) -> bool {
        panel_hidden_in(&self.root, panel).unwrap_or(false)
    }

    /// Size stored on the leaf's parent split (None if the panel is missing or
    /// is the root).
    pub fn panel_size(&self, panel: PanelId) -> Option<LayoutSize> {
        panel_spec_in(&self.root, panel)
    }

    /// Pixel width of the library pane when it has a numeric split size.
    pub fn library_width(&self) -> Option<f32> {
        match self.panel_size(PanelId::Library) {
            Some(LayoutSize::Px(px)) => Some(clamp_library_width(px)),
            _ => None,
        }
    }

    /// Sets a leaf's hidden flag. Returns true when the tree changed.
    pub fn set_panel_hidden(&mut self, panel: PanelId, hidden: bool) -> bool {
        set_panel_hidden_in(&mut self.root, panel, hidden)
    }

    /// Sets the numeric size of a direct panel leaf (keeps a fill slot intact).
    pub fn set_panel_size(&mut self, panel: PanelId, size: LayoutSize) -> bool {
        set_panel_size_in(&mut self.root, panel, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes_of(node: &LayoutNode) -> &[LayoutSize] {
        match node {
            LayoutNode::Split { sizes, .. } => sizes,
            LayoutNode::Panel { .. } => &[],
        }
    }

    #[test]
    fn default_layout_round_trips_json_and_keeps_legacy_flags() {
        let layout = LayoutConfig::default_layout(432.0, true, false);
        let json = serde_json::to_value(&layout).expect("serialize layout");
        assert_eq!(json["version"], serde_json::json!(1));
        assert_eq!(json["preset"], serde_json::json!("default"));
        assert_eq!(json["root"]["type"], serde_json::json!("split"));
        assert_eq!(json["root"]["direction"], serde_json::json!("row"));
        assert_eq!(json["root"]["sizes"][0], serde_json::json!(432.0));
        assert_eq!(json["root"]["sizes"][1], serde_json::json!("fill"));
        assert_eq!(
            json["root"]["children"][0],
            serde_json::json!({"type": "panel", "panel": "library", "hidden": true})
        );
        assert_eq!(
            json["root"]["children"][1]["sizes"],
            serde_json::json!(["auto", "fill"])
        );
        let parsed: LayoutConfig = serde_json::from_value(json).expect("parse layout");
        assert_eq!(parsed, layout);
        assert!(parsed.panel_hidden(PanelId::Library));
        assert!(!parsed.panel_hidden(PanelId::Playlist));
        assert_eq!(parsed.library_width(), Some(432.0));
    }

    #[test]
    fn normalized_rejects_bad_trees_and_clamps_sizes() {
        let mut layout = LayoutConfig::default_layout(9999.0, false, false);
        if let LayoutNode::Split { sizes, .. } = &mut layout.root {
            sizes[0] = LayoutSize::Px(9999.0);
        }
        let normalized = layout.clone().normalized().expect("clamped");
        assert_eq!(normalized.library_width(), Some(MAX_LIBRARY_WIDTH));

        let mut duplicate = layout.clone();
        if let LayoutNode::Split { children, .. } = &mut duplicate.root {
            children[1] = children[0].clone();
        }
        assert!(duplicate.normalized().is_err());

        let mut bad_version = layout.clone();
        bad_version.version = 99;
        assert!(bad_version.normalized().is_err());

        let mut two_fills = layout.clone();
        if let LayoutNode::Split { sizes, .. } = &mut two_fills.root {
            sizes[0] = LayoutSize::Fill;
        }
        assert!(two_fills.normalized().is_err());

        let mut bad_sizes = layout;
        if let LayoutNode::Split { sizes, .. } = &mut bad_sizes.root {
            sizes.pop();
        }
        assert!(bad_sizes.normalized().is_err());

        // Every built-in preset id (top/bottom player variants included) is
        // preserved instead of falling back to "custom".
        for known in [
            LAYOUT_PRESET_DEFAULT,
            LAYOUT_PRESET_PLAYER_TOP,
            LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT,
            LAYOUT_PRESET_PLAYER_BOTTOM,
            LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT,
            LAYOUT_PRESET_LIBRARY_RIGHT,
            LAYOUT_PRESET_CUSTOM,
        ] {
            let mut preset = LayoutConfig::default_layout(310.0, false, false);
            preset.preset = known.to_string();
            assert_eq!(
                preset.normalized().expect("known preset").preset,
                known,
                "preset {known} must survive normalization"
            );
        }
    }

    #[test]
    fn hidden_and_size_updates_edit_leaves_without_breaking_fill() {
        let mut layout = LayoutConfig::default_layout(310.0, false, false);
        assert!(layout.set_panel_hidden(PanelId::Playlist, true));
        assert!(!layout.set_panel_hidden(PanelId::Playlist, true));
        assert!(layout.panel_hidden(PanelId::Playlist));

        assert!(layout.set_panel_size(PanelId::Library, LayoutSize::Px(420.0)));
        assert_eq!(layout.library_width(), Some(420.0));
        // The library split keeps its one fill slot; fill cannot be overwritten.
        let root_sizes = sizes_of(&layout.root);
        assert_eq!(root_sizes, &[LayoutSize::Px(420.0), LayoutSize::Fill]);
        assert!(!layout.set_panel_size(PanelId::Library, LayoutSize::Fill));
        assert_eq!(sizes_of(&layout.root)[1], LayoutSize::Fill);

        let parsed: LayoutConfig =
            serde_json::from_str(&serde_json::to_string(&layout).expect("json")).expect("parse");
        assert_eq!(parsed, layout);
    }
}
