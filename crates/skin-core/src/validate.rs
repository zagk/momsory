//! Semantic validation with actionable, path-addressed diagnostics.

use std::collections::HashMap;
use std::path::{Component, Path};

use serde::Serialize;

use crate::bindings::{ACTIONS, BOOLEAN_BINDINGS, NUMBER_BINDINGS, TEXT_BINDINGS};
use crate::model::*;

/// Maximum total number of elements (including container children).
const MAX_ELEMENTS: usize = 512;
/// Maximum container nesting depth (a container holding a container is depth 2).
const MAX_CONTAINER_DEPTH: usize = 8;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub path: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Diagnostic {
    pub fn new(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            path: path.into(),
            message: message.into(),
            hint: None,
        }
    }

    pub fn with_hint(
        code: &str,
        path: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            path: path.into(),
            message: message.into(),
            hint: Some(hint.into()),
        }
    }
}

pub fn validate(skin: &Skin, base_dir: Option<&Path>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    if skin.format_version != FORMAT_VERSION {
        diagnostics.push(Diagnostic::with_hint(
            "UNSUPPORTED_FORMAT_VERSION",
            "$.formatVersion",
            format!("formatVersion {} is not supported", skin.format_version),
            format!("Use formatVersion {FORMAT_VERSION}."),
        ));
    }
    if !is_kebab_id(&skin.id, 2) {
        diagnostics.push(Diagnostic::with_hint(
            "INVALID_SKIN_ID",
            "$.id",
            format!("invalid skin id '{}'", skin.id),
            "Use lowercase letters, digits and single hyphens (2-64 chars), e.g. 'my-skin'. The skin folder name must match this id for user skins.",
        ));
    }
    if skin.name.trim().is_empty() {
        diagnostics.push(Diagnostic::new(
            "EMPTY_SKIN_NAME",
            "$.name",
            "name must not be empty",
        ));
    }
    check_size(&skin.size, &mut diagnostics);
    validate_theme(skin, &mut diagnostics);
    validate_resources(skin, base_dir, &mut diagnostics);
    validate_shape(skin, &mut diagnostics);

    if skin.elements.is_empty() {
        diagnostics.push(Diagnostic::new(
            "NO_ELEMENTS",
            "$.elements",
            "a skin needs at least one element",
        ));
    }

    let total = crate::count_elements(&skin.elements);
    if total > MAX_ELEMENTS {
        diagnostics.push(Diagnostic::with_hint(
            "TOO_MANY_ELEMENTS",
            "$.elements",
            format!("skin has {total} elements (max {MAX_ELEMENTS}, including container children)"),
            "Reduce the number of elements or split the skin into simpler sections.",
        ));
    }

    let mut seen_ids: HashMap<String, String> = HashMap::new();
    validate_elements(
        skin,
        &skin.elements,
        "elements",
        0,
        &skin.size,
        "skin",
        &mut seen_ids,
        &mut diagnostics,
    );

    diagnostics
}

#[allow(clippy::too_many_arguments)]
fn validate_elements(
    skin: &Skin,
    elements: &[Element],
    base_path: &str,
    depth: usize,
    bounds: &Size,
    bounds_name: &str,
    seen_ids: &mut HashMap<String, String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for (index, element) in elements.iter().enumerate() {
        let base = format!("{base_path}[{index}]");
        let id = element.id();
        let rect = element.rect();

        if !is_kebab_id(id, 1) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_ELEMENT_ID",
                format!("{base}.id"),
                format!("invalid element id '{id}'"),
                "Use lowercase letters, digits and single hyphens, e.g. 'time-current'.",
            ));
        }
        if let Some(first_path) = seen_ids.insert(id.to_string(), base.clone()) {
            diagnostics.push(Diagnostic::with_hint(
                "DUPLICATE_ELEMENT_ID",
                format!("{base}.id"),
                format!("duplicate element id '{id}'"),
                format!("Already used at {first_path}. Every element id must be unique across the whole skin, including container children."),
            ));
        }
        check_rect(
            rect,
            bounds,
            bounds_name,
            &format!("{base}.rect"),
            diagnostics,
        );
        validate_anchor(element.anchor(), &format!("{base}.anchor"), diagnostics);

        match element {
            Element::Image(item) => validate_image(skin, item, &base, diagnostics),
            Element::Text(item) => validate_text(skin, item, &base, diagnostics),
            Element::Button(item) => validate_button(skin, item, &base, diagnostics),
            Element::Slider(item) => validate_slider(skin, item, &base, false, false, diagnostics),
            Element::SeekBar(item) => validate_slider(skin, item, &base, true, false, diagnostics),
            Element::Knob(item) => validate_slider(skin, item, &base, false, true, diagnostics),
            Element::CoverArt(item) => validate_cover_art(item, &base, diagnostics),
            Element::Spectrum(item) => validate_spectrum(skin, item, &base, diagnostics),
            Element::VuMeter(item) => validate_vu_meter(skin, item, &base, diagnostics),
            Element::Animator(item) => validate_animator(skin, item, &base, diagnostics),
            Element::Container(item) => {
                if let Some(radius) = item.radius {
                    if !radius.is_finite() || radius < 0.0 {
                        diagnostics.push(Diagnostic::new(
                            "INVALID_RADIUS",
                            format!("{base}.radius"),
                            "radius must be >= 0",
                        ));
                    }
                }
                if depth >= MAX_CONTAINER_DEPTH {
                    diagnostics.push(Diagnostic::with_hint(
                        "CONTAINER_TOO_DEEP",
                        format!("{base}.children"),
                        format!(
                            "containers can be nested at most {MAX_CONTAINER_DEPTH} levels deep"
                        ),
                        "Reduce nesting or move elements into an existing container.",
                    ));
                    continue;
                }
                let child_bounds = Size {
                    width: item.rect[2],
                    height: item.rect[3],
                };
                validate_elements(
                    skin,
                    &item.children,
                    &format!("{base}.children"),
                    depth + 1,
                    &child_bounds,
                    "container",
                    seen_ids,
                    diagnostics,
                );
            }
        }
    }
}

fn validate_anchor(anchor: &Anchor, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    let mut seen: Vec<AnchorEdge> = Vec::new();
    for edge in &anchor.0 {
        if seen.contains(edge) {
            let name = edge_name(*edge);
            diagnostics.push(Diagnostic::with_hint(
                "DUPLICATE_ANCHOR",
                path,
                format!("anchor lists '{name}' more than once"),
                "List each edge at most once: [\"left\", \"top\", \"right\", \"bottom\"]. Omit anchor for the default [\"left\", \"top\"]; use [] to center on both axes.",
            ));
        } else {
            seen.push(*edge);
        }
    }
}

fn edge_name(edge: AnchorEdge) -> &'static str {
    match edge {
        AnchorEdge::Left => "left",
        AnchorEdge::Top => "top",
        AnchorEdge::Right => "right",
        AnchorEdge::Bottom => "bottom",
    }
}

fn check_size(size: &Size, diagnostics: &mut Vec<Diagnostic>) {
    let valid = size.width.is_finite()
        && size.height.is_finite()
        && size.width >= 120.0
        && size.height >= 60.0
        && size.width <= 4000.0
        && size.height <= 4000.0;
    if !valid {
        diagnostics.push(Diagnostic::with_hint(
            "INVALID_SIZE",
            "$.size",
            format!("invalid skin size {}x{}", size.width, size.height),
            "Width and height must be between 120x60 and 4000x4000 pixels.",
        ));
    }
}

fn check_rect(
    rect: [f32; 4],
    bounds: &Size,
    bounds_name: &str,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let [x, y, width, height] = rect;
    if !rect.iter().all(|value| value.is_finite()) {
        diagnostics.push(Diagnostic::new(
            "INVALID_RECT",
            path,
            "rect must contain four finite numbers [x, y, width, height]",
        ));
        return;
    }
    if width <= 0.0 || height <= 0.0 {
        diagnostics.push(Diagnostic::with_hint(
            "INVALID_RECT",
            path,
            format!("rect width/height must be positive (got {width}x{height})"),
            "rect = [x, y, width, height] in pixels (relative to the parent container, or the skin for top-level elements).",
        ));
    }
    if x < 0.0 || y < 0.0 {
        diagnostics.push(Diagnostic::with_hint(
            "RECT_OUT_OF_BOUNDS",
            path,
            format!("rect starts outside the {bounds_name} ({x}, {y})"),
            format!("x and y must be >= 0 (coordinates are relative to the {bounds_name})."),
        ));
    }
    if x + width > bounds.width + 0.01 || y + height > bounds.height + 0.01 {
        diagnostics.push(Diagnostic::with_hint(
            "RECT_OUT_OF_BOUNDS",
            path,
            format!(
                "rect ends at ({}, {}) which exceeds {bounds_name} size {}x{}",
                x + width,
                y + height,
                bounds.width,
                bounds.height
            ),
            format!(
                "Keep x + width <= {} and y + height <= {} for this {bounds_name}.",
                bounds.width, bounds.height
            ),
        ));
    }
}

fn validate_theme(skin: &Skin, diagnostics: &mut Vec<Diagnostic>) {
    if let Some(chrome) = &skin.chrome {
        if !CHROME_PRESETS.contains(&chrome.as_str()) {
            diagnostics.push(Diagnostic::with_hint(
                "UNKNOWN_CHROME_THEME",
                "$.chrome",
                format!("unknown chrome theme preset '{chrome}'"),
                format!(
                    "Use one of: {} (or omit `chrome` to auto-derive the chrome palette from theme.colors).",
                    CHROME_PRESETS
                        .iter()
                        .map(|preset| format!("\"{preset}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }
    if let Some(palette) = &skin.chrome_palette {
        for (field, value) in [
            ("panel", &palette.panel),
            ("panelAlt", &palette.panel_alt),
            ("text", &palette.text),
            ("muted", &palette.muted),
            ("border", &palette.border),
            ("control", &palette.control),
            ("onControl", &palette.on_control),
            ("accent", &palette.accent),
            ("accentAlt", &palette.accent_alt),
        ] {
            if !is_plausible_css_color(value) {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_CHROME_PALETTE_COLOR",
                    format!("$.chromePalette.{field}"),
                    format!("'{value}' is not a supported color value"),
                    "Use #rgb, #rrggbb, #rrggbbaa, rgb(...) or rgba(...).",
                ));
            }
        }
    }
    for (name, value) in &skin.theme.colors {
        if !is_kebab_id(name, 1) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_COLOR_TOKEN",
                format!("theme.colors.{name}"),
                format!("invalid color token name '{name}'"),
                "Use lowercase kebab-case token names, e.g. 'accent' or 'panel-bg'.",
            ));
        }
        if !is_plausible_css_color(value) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_COLOR_VALUE",
                format!("theme.colors.{name}"),
                format!("'{value}' is not a supported color value"),
                "Use #rgb, #rrggbb, #rrggbbaa, rgb(...) or rgba(...).",
            ));
        }
    }
    for (name, value) in &skin.theme.fonts {
        if !is_kebab_id(name, 1) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_FONT_TOKEN",
                format!("theme.fonts.{name}"),
                format!("invalid font token name '{name}'"),
                "Use lowercase kebab-case token names, e.g. 'title' or 'mono'.",
            ));
        }
        if value.trim().is_empty() {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_FONT_VALUE",
                format!("theme.fonts.{name}"),
                "font token value must not be empty",
                "Use a CSS font shorthand, e.g. \"700 22px 'Segoe UI', sans-serif\".",
            ));
        }
    }
}

fn validate_resources(skin: &Skin, base_dir: Option<&Path>, diagnostics: &mut Vec<Diagnostic>) {
    for (key, resource) in &skin.resources {
        if !is_kebab_id(key, 1) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_RESOURCE_KEY",
                format!("resources.{key}"),
                format!("invalid resource key '{key}'"),
                "Use lowercase kebab-case keys, e.g. 'icon-play'.",
            ));
        }
        let path = format!("resources.{key}.src");
        let src = resource.src.trim();
        if src.is_empty() {
            diagnostics.push(Diagnostic::new(
                "EMPTY_RESOURCE_SRC",
                path,
                "resource src must not be empty",
            ));
            continue;
        }
        let src_path = Path::new(src);
        let unsafe_path = src_path.is_absolute()
            || src_path.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            });
        if unsafe_path {
            diagnostics.push(Diagnostic::with_hint(
                "UNSAFE_RESOURCE_PATH",
                path,
                format!("resource path '{src}' must stay inside the skin folder"),
                "Use a relative path such as 'assets/bg.svg' (no leading slash, no '..').",
            ));
            continue;
        }
        if !is_allowed_asset(src) {
            diagnostics.push(Diagnostic::with_hint(
                "UNSUPPORTED_ASSET_TYPE",
                path.clone(),
                format!("unsupported asset type '{src}'"),
                "Supported extensions: .svg, .png, .jpg, .jpeg, .webp, .gif, .bmp.",
            ));
        }
        if let Some(base) = base_dir {
            let resolved = base.join(src_path);
            if !resolved.is_file() {
                diagnostics.push(Diagnostic::with_hint(
                    "MISSING_ASSET",
                    path,
                    format!("asset file was not found: {}", resolved.display()),
                    format!("Create the file at '{src}' inside the skin folder."),
                ));
            }
        }
    }
}

fn validate_shape(skin: &Skin, diagnostics: &mut Vec<Diagnostic>) {
    let Some(shape) = &skin.shape else {
        return;
    };
    match shape {
        SkinShape::Ellipse => {}
        SkinShape::RoundedRect { radius } => {
            if !radius.is_finite() || *radius < 0.0 {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_SHAPE_RADIUS",
                    "$.shape.radius",
                    "shape radius must be a finite number >= 0",
                    "Use pixels, e.g. 24.",
                ));
            }
        }
        SkinShape::Polygon { points } => {
            if !(3..=256).contains(&points.len()) {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_SHAPE_POLYGON",
                    "$.shape.points",
                    format!("polygon needs 3..=256 points (got {})", points.len()),
                    "Provide normalized [x, y] pairs in 0..=1, e.g. [[0.5,0],[1,1],[0,1]].",
                ));
            } else if let Some((index, point)) = points
                .iter()
                .enumerate()
                .find(|(_, [x, y])| {
                    !x.is_finite() || !y.is_finite() || *x < 0.0 || *x > 1.0 || *y < 0.0 || *y > 1.0
                })
            {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_SHAPE_POLYGON",
                    format!("$.shape.points[{index}]"),
                    format!("polygon point {point:?} must be normalized within 0..=1"),
                    "Scale window-relative coordinates to 0..=1.",
                ));
            } else {
                let mut area = 0.0f32;
                for index in 0..points.len() {
                    let [x1, y1] = points[index];
                    let [x2, y2] = points[(index + 1) % points.len()];
                    area += x1 * y2 - x2 * y1;
                }
                if !area.is_finite() || area.abs() < 1e-6 {
                    diagnostics.push(Diagnostic::with_hint(
                        "INVALID_SHAPE_POLYGON",
                        "$.shape.points",
                        "polygon area is zero",
                        "Use at least three non-collinear points.",
                    ));
                }
            }
        }
        SkinShape::Mask { resource } => {
            check_resource_ref(skin, resource, "$.shape.resource", diagnostics);
        }
    }
}

fn validate_image(skin: &Skin, item: &ImageElement, base: &str, diagnostics: &mut Vec<Diagnostic>) {
    if item.resource.is_none() && item.color.is_none() {
        diagnostics.push(Diagnostic::with_hint(
            "IMAGE_NO_SOURCE",
            format!("{base}.resource"),
            "Image needs either `resource` or `color`",
            "Add resource: \"<resource-key>\" (see resources.*) or color: \"<theme-color-token>\".",
        ));
    }
    if let Some(resource) = &item.resource {
        check_resource_ref(skin, resource, &format!("{base}.resource"), diagnostics);
    }
    if let Some(color) = &item.color {
        check_color_token(skin, color, &format!("{base}.color"), diagnostics);
    }
    if let Some(color) = &item.color_playing {
        check_color_token(skin, color, &format!("{base}.colorPlaying"), diagnostics);
    }
    if let Some(color) = &item.color_paused {
        check_color_token(skin, color, &format!("{base}.colorPaused"), diagnostics);
    }
    if let Some(binding) = &item.visible_when {
        check_boolean_binding(binding, &format!("{base}.visibleWhen"), diagnostics);
    }
    if let Some(opacity) = item.opacity {
        if !(0.0..=1.0).contains(&opacity) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_OPACITY",
                format!("{base}.opacity"),
                format!("opacity {opacity} is out of range"),
                "opacity must be between 0 and 1.",
            ));
        }
    }
    if let Some(radius) = item.radius {
        if !radius.is_finite() || radius < 0.0 {
            diagnostics.push(Diagnostic::new(
                "INVALID_RADIUS",
                format!("{base}.radius"),
                "radius must be >= 0",
            ));
        }
    }
    if let Some(inset) = item.inset {
        let [left, top, right, bottom] = inset;
        if ![left, top, right, bottom]
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
        {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_IMAGE_INSET",
                format!("{base}.inset"),
                "inset must be [left, top, right, bottom] with finite values >= 0",
                "Example: [8, 8, 8, 8] for a 8px rounded-corner frame.",
            ));
        } else {
            if item.resource.is_none() {
                diagnostics.push(Diagnostic::with_hint(
                    "IMAGE_INSET_NO_RESOURCE",
                    format!("{base}.inset"),
                    "9-slice inset requires a resource image",
                    "Add resource: \"<resource-key>\" or remove inset.",
                ));
            }
            if left + right >= item.rect[2] || top + bottom >= item.rect[3] {
                diagnostics.push(Diagnostic::with_hint(
                    "IMAGE_INSET_TOO_LARGE",
                    format!("{base}.inset"),
                    format!(
                        "inset ({left}+{right} horizontal, {top}+{bottom} vertical) does not fit rect {}x{}",
                        item.rect[2], item.rect[3]
                    ),
                    "Keep left + right < rect width and top + bottom < rect height.",
                ));
            }
        }
    }
}

fn validate_text(skin: &Skin, item: &TextElement, base: &str, diagnostics: &mut Vec<Diagnostic>) {
    if item.bind.is_none() && item.text.is_none() {
        diagnostics.push(Diagnostic::with_hint(
            "TEXT_NO_CONTENT",
            format!("{base}.bind"),
            "Text needs either `bind` or `text`",
            "Use bind for live data (e.g. \"track.title\") or text for static labels.",
        ));
    }
    if let Some(bind) = &item.bind {
        if !is_text_binding(bind) {
            diagnostics.push(Diagnostic::with_hint(
                "UNKNOWN_BINDING",
                format!("{base}.bind"),
                format!("unknown text binding '{bind}'"),
                format!("Available text bindings: {}", text_binding_names()),
            ));
        }
    }
    if let Some(style) = &item.style {
        if let Some(font) = &style.font {
            check_font_token(skin, font, &format!("{base}.style.font"), diagnostics);
        }
        if let Some(color) = &style.color {
            check_color_token(skin, color, &format!("{base}.style.color"), diagnostics);
        }
        if let Some(opacity) = style.opacity {
            if !(0.0..=1.0).contains(&opacity) {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_OPACITY",
                    format!("{base}.style.opacity"),
                    format!("opacity {opacity} is out of range"),
                    "opacity must be between 0 and 1.",
                ));
            }
        }
    }
}

fn validate_button(
    skin: &Skin,
    item: &ButtonElement,
    base: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    check_resource_ref(skin, &item.resource, &format!("{base}.resource"), diagnostics);
    if let Some(resource) = &item.hover_resource {
        check_resource_ref(skin, resource, &format!("{base}.hoverResource"), diagnostics);
    }
    if let Some(resource) = &item.pressed_resource {
        check_resource_ref(skin, resource, &format!("{base}.pressedResource"), diagnostics);
    }
    if let Some(resource) = &item.disabled_resource {
        check_resource_ref(
            skin,
            resource,
            &format!("{base}.disabledResource"),
            diagnostics,
        );
    }
    if let Some(alternate) = &item.alternate {
        check_resource_ref(
            skin,
            &alternate.resource,
            &format!("{base}.alternate.resource"),
            diagnostics,
        );
        check_boolean_binding(
            &alternate.when,
            &format!("{base}.alternate.when"),
            diagnostics,
        );
    }
    check_action(&item.action, "button", &format!("{base}.action"), diagnostics);
    if let Some(binding) = &item.disabled_when {
        check_boolean_binding(binding, &format!("{base}.disabledWhen"), diagnostics);
    }
    if let Some(binding) = &item.active_when {
        check_boolean_binding(binding, &format!("{base}.activeWhen"), diagnostics);
    }
}

fn validate_slider(
    skin: &Skin,
    item: &SliderElement,
    base: &str,
    seek_bar: bool,
    is_knob: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    check_number_binding(&item.bind, &format!("{base}.bind"), diagnostics);
    if let Some(max_bind) = &item.max_bind {
        check_number_binding(max_bind, &format!("{base}.maxBind"), diagnostics);
    }
    check_action(&item.action, "slider", &format!("{base}.action"), diagnostics);

    if item.action == "player.seek" {
        if item.bind != "player.positionMs" {
            diagnostics.push(Diagnostic::with_hint(
                "SLIDER_BINDING_MISMATCH",
                format!("{base}.bind"),
                format!("player.seek slider must bind to 'player.positionMs' (got '{}')", item.bind),
                "Set bind: \"player.positionMs\" and maxBind: \"player.durationMs\".",
            ));
        }
        if item.max_bind.as_deref() != Some("player.durationMs") {
            diagnostics.push(Diagnostic::with_hint(
                "SLIDER_BINDING_MISMATCH",
                format!("{base}.maxBind"),
                "player.seek slider should use maxBind: \"player.durationMs\"",
                "Add maxBind: \"player.durationMs\" so the slider knows the track length.",
            ));
        }
    } else if item.action == "player.setVolume" {
        if item.bind != "player.volume" {
            diagnostics.push(Diagnostic::with_hint(
                "SLIDER_BINDING_MISMATCH",
                format!("{base}.bind"),
                format!("volume slider must bind to 'player.volume' (got '{}')", item.bind),
                "Set bind: \"player.volume\" and omit maxBind.",
            ));
        }
        if item.max_bind.is_some() {
            diagnostics.push(Diagnostic::with_hint(
                "SLIDER_BINDING_MISMATCH",
                format!("{base}.maxBind"),
                "volume slider must not set maxBind (range is fixed 0..1)",
                "Remove maxBind.",
            ));
        }
    } else if seek_bar {
        diagnostics.push(Diagnostic::with_hint(
            "INVALID_ACTION_FOR_WIDGET",
            format!("{base}.action"),
            "SeekBar requires action 'player.seek'",
            "Use action: \"player.seek\" with bind: \"player.positionMs\" and maxBind: \"player.durationMs\".",
        ));
    }

    if let Some(style) = &item.style {
        if let Some(token) = &style.track_color {
            check_color_token(skin, token, &format!("{base}.style.trackColor"), diagnostics);
        }
        if let Some(token) = &style.fill_color {
            check_color_token(skin, token, &format!("{base}.style.fillColor"), diagnostics);
        }
        if let Some(token) = &style.thumb_color {
            check_color_token(skin, token, &format!("{base}.style.thumbColor"), diagnostics);
        }
        if let Some(size) = style.thumb_size {
            if !size.is_finite() || size <= 0.0 {
                diagnostics.push(Diagnostic::new(
                    "INVALID_SIZE_VALUE",
                    format!("{base}.style.thumbSize"),
                    "thumbSize must be > 0",
                ));
            }
        }
        if let Some(height) = style.track_height {
            if !height.is_finite() || height <= 0.0 {
                diagnostics.push(Diagnostic::new(
                    "INVALID_SIZE_VALUE",
                    format!("{base}.style.trackHeight"),
                    "trackHeight must be > 0",
                ));
            }
        }
        for (key, resource, path) in [
            ("trackResource", style.track_resource.as_ref(), "trackResource"),
            ("fillResource", style.fill_resource.as_ref(), "fillResource"),
            ("thumbResource", style.thumb_resource.as_ref(), "thumbResource"),
            ("capResource", style.cap_resource.as_ref(), "capResource"),
        ] {
            if let Some(resource) = resource {
                check_resource_ref(
                    skin,
                    resource,
                    &format!("{base}.style.{path}"),
                    diagnostics,
                );
                let allowed = if is_knob {
                    matches!(key, "trackResource" | "capResource")
                } else {
                    matches!(key, "trackResource" | "fillResource" | "thumbResource")
                };
                if !allowed {
                    diagnostics.push(Diagnostic::with_hint(
                        "UNSUPPORTED_STYLE_RESOURCE",
                        format!("{base}.style.{path}"),
                        format!(
                            "{key} is not supported on {}",
                            if is_knob { "Knob" } else { "Slider/SeekBar" }
                        ),
                        if is_knob {
                            "Knob accepts trackResource (dial backdrop) and capResource (center cap image); use thumbResource/fillResource on Slider/SeekBar."
                        } else {
                            "Slider/SeekBar accept trackResource, fillResource and thumbResource; use capResource on Knob."
                        },
                    ));
                }
            }
        }
    }
}

fn validate_cover_art(
    item: &CoverArtElement,
    base: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some(radius) = item.radius {
        if !radius.is_finite() || radius < 0.0 {
            diagnostics.push(Diagnostic::new(
                "INVALID_RADIUS",
                format!("{base}.radius"),
                "radius must be >= 0",
            ));
        }
    }
}

fn validate_spectrum(
    skin: &Skin,
    item: &SpectrumElement,
    base: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some(bars) = item.bars {
        if !(8..=64).contains(&bars) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_SPECTRUM_BARS",
                format!("{base}.bars"),
                format!("bars {bars} is out of range"),
                "Use between 8 and 64 bars (default 24).",
            ));
        }
    }
    if let Some(style) = &item.style {
        if let Some(token) = &style.low_color {
            check_color_token(skin, token, &format!("{base}.style.lowColor"), diagnostics);
        }
        if let Some(token) = &style.high_color {
            check_color_token(skin, token, &format!("{base}.style.highColor"), diagnostics);
        }
        if let Some(gap) = style.gap {
            if !gap.is_finite() || gap < 0.0 {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_SPECTRUM_GAP",
                    format!("{base}.style.gap"),
                    "gap must be >= 0",
                    "Use pixels, e.g. 2.",
                ));
            }
        }
    }
}

fn validate_vu_meter(
    skin: &Skin,
    item: &VuMeterElement,
    base: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some(segments) = item.segments {
        if !(4..=32).contains(&segments) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_METER_SEGMENTS",
                format!("{base}.segments"),
                format!("segments {segments} is out of range"),
                "Use between 4 and 32 LED segments (default 12).",
            ));
        }
    }
    if let Some(style) = &item.style {
        for (token, path) in [
            (style.low_color.as_ref(), "lowColor"),
            (style.mid_color.as_ref(), "midColor"),
            (style.high_color.as_ref(), "highColor"),
            (style.off_color.as_ref(), "offColor"),
            (style.peak_color.as_ref(), "peakColor"),
        ] {
            if let Some(token) = token {
                check_color_token(skin, token, &format!("{base}.style.{path}"), diagnostics);
            }
        }
        if let Some(gap) = style.gap {
            if !gap.is_finite() || gap < 0.0 {
                diagnostics.push(Diagnostic::with_hint(
                    "INVALID_METER_GAP",
                    format!("{base}.style.gap"),
                    "gap must be >= 0",
                    "Use pixels, e.g. 2.",
                ));
            }
        }
    }
}

fn validate_animator(
    skin: &Skin,
    item: &AnimatorElement,
    base: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    check_resource_ref(skin, &item.resource, &format!("{base}.resource"), diagnostics);
    if !(2..=64).contains(&item.frames) {
        diagnostics.push(Diagnostic::with_hint(
            "INVALID_ANIMATOR_FRAMES",
            format!("{base}.frames"),
            format!("frames {} is out of range", item.frames),
            "Use between 2 and 64 frames laid out left-to-right in one sprite strip.",
        ));
    }
    if let Some(fps) = item.fps {
        if !fps.is_finite() || !(1.0..=60.0).contains(&fps) {
            diagnostics.push(Diagnostic::with_hint(
                "INVALID_ANIMATOR_FPS",
                format!("{base}.fps"),
                format!("fps {fps} is out of range"),
                "Use a value between 1 and 60 (default 12).",
            ));
        }
    }
    if let Some(binding) = &item.play_when {
        check_boolean_binding(binding, &format!("{base}.playWhen"), diagnostics);
    }
}

fn check_resource_ref(skin: &Skin, key: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if !skin.resources.contains_key(key) {
        diagnostics.push(Diagnostic::with_hint(
            "UNKNOWN_RESOURCE",
            path,
            format!("unknown resource '{key}'"),
            resources_hint(skin),
        ));
    }
}

fn check_color_token(skin: &Skin, token: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if !skin.theme.colors.contains_key(token) {
        diagnostics.push(Diagnostic::with_hint(
            "UNKNOWN_COLOR_TOKEN",
            path,
            format!("unknown color token '{token}'"),
            format!("Available color tokens: {}", keys_hint(skin.theme.colors.keys())),
        ));
    }
}

fn check_font_token(skin: &Skin, token: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if !skin.theme.fonts.contains_key(token) {
        diagnostics.push(Diagnostic::with_hint(
            "UNKNOWN_FONT_TOKEN",
            path,
            format!("unknown font token '{token}'"),
            format!("Available font tokens: {}", keys_hint(skin.theme.fonts.keys())),
        ));
    }
}

fn check_boolean_binding(binding: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if !BOOLEAN_BINDINGS.iter().any(|spec| spec.name == binding) {
        diagnostics.push(Diagnostic::with_hint(
            "UNKNOWN_BINDING",
            path,
            format!("unknown boolean binding '{binding}'"),
            format!("Available boolean bindings: {}", boolean_binding_names()),
        ));
    }
}

fn check_number_binding(binding: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if !NUMBER_BINDINGS.iter().any(|spec| spec.name == binding) {
        diagnostics.push(Diagnostic::with_hint(
            "UNKNOWN_BINDING",
            path,
            format!("unknown number binding '{binding}'"),
            format!("Available number bindings: {}", number_binding_names()),
        ));
    }
}

fn check_action(action: &str, expected_kind: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    match ACTIONS.iter().find(|spec| spec.name == action) {
        None => {
            let names: Vec<&str> = ACTIONS
                .iter()
                .filter(|spec| spec.kind == expected_kind)
                .map(|spec| spec.name)
                .collect();
            diagnostics.push(Diagnostic::with_hint(
                "UNKNOWN_ACTION",
                path,
                format!("unknown action '{action}'"),
                format!("Available {expected_kind} actions: {}", names.join(", ")),
            ));
        }
        Some(spec) if spec.kind != expected_kind => {
            let names: Vec<&str> = ACTIONS
                .iter()
                .filter(|item| item.kind == expected_kind)
                .map(|item| item.name)
                .collect();
            diagnostics.push(Diagnostic::with_hint(
                "ACTION_KIND_MISMATCH",
                path,
                format!("action '{action}' is a {} action, not usable here", spec.kind),
                format!("Available {expected_kind} actions: {}", names.join(", ")),
            ));
        }
        _ => {}
    }
}

fn is_text_binding(name: &str) -> bool {
    TEXT_BINDINGS.iter().any(|spec| spec.name == name)
}

fn text_binding_names() -> String {
    TEXT_BINDINGS
        .iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn boolean_binding_names() -> String {
    BOOLEAN_BINDINGS
        .iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn number_binding_names() -> String {
    NUMBER_BINDINGS
        .iter()
        .map(|spec| spec.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn resources_hint(skin: &Skin) -> String {
    if skin.resources.is_empty() {
        "No resources declared yet; add entries under resources (name -> { src }).".to_string()
    } else {
        format!(
            "Available resources: {}",
            keys_hint(skin.resources.keys())
        )
    }
}

fn keys_hint<'a>(keys: impl Iterator<Item = &'a String>) -> String {
    let list: Vec<&str> = keys.map(String::as_str).collect();
    if list.is_empty() {
        "(none declared)".to_string()
    } else {
        list.join(", ")
    }
}

pub(crate) fn is_kebab_id(value: &str, min_len: usize) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < min_len || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    if last == b'-' || value.contains("--") {
        return false;
    }
    bytes
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn is_plausible_css_color(value: &str) -> bool {
    let trimmed = value.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    (trimmed.starts_with("rgb(") || trimmed.starts_with("rgba(")) && trimmed.ends_with(')')
}

fn is_allowed_asset(src: &str) -> bool {
    let ext = Path::new(src)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("svg" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
    )
}
