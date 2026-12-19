//! Deterministic offline preview renderer for skins (`skin preview`).
//!
//! The skin model is translated into an SVG document (fixture track/labels,
//! playing state, frame 0 of animations) and rasterized to PNG with resvg.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use base64::{engine::general_purpose::STANDARD, Engine as _};

use crate::model::*;

/// Playback state used by the preview fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewState {
    #[default]
    Playing,
    Paused,
    Stopped,
}

impl PreviewState {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "playing" | "play" => Some(Self::Playing),
            "paused" | "pause" => Some(Self::Paused),
            "stopped" | "stop" => Some(Self::Stopped),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }
}

/// Custom fixture values for the preview (`skin preview --title ...`):
/// track metadata, playback times, volume and queue length.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewFixture {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub file_name: String,
    pub path: String,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub volume: f32,
    pub queue_length: u32,
}

impl Default for PreviewFixture {
    fn default() -> Self {
        Self {
            title: "Midnight Drive".to_string(),
            artist: "momsory".to_string(),
            album: "Demo Album".to_string(),
            file_name: "midnight-drive.mp3".to_string(),
            path: "C:/Music/midnight-drive.mp3".to_string(),
            duration_ms: 225_000,
            position_ms: 67_000,
            volume: 0.7,
            queue_length: 12,
        }
    }
}

impl PreviewFixture {
    /// Formats milliseconds as `m:ss` (total minutes, e.g. 225000 -> `3:45`).
    pub fn format_time(ms: u64) -> String {
        let total_seconds = ms / 1000;
        format!("{}:{:02}", total_seconds / 60, total_seconds % 60)
    }
}

/// Preview fixture options (`skin preview --state`, `--frame`, custom fixture).
#[derive(Debug, Clone, Default)]
pub struct PreviewOptions {
    pub state: PreviewState,
    /// Animator frame index, taken modulo each widget's `frames`.
    pub frame: usize,
    /// Custom track/times/volume fixture; `None` uses the built-in demo values.
    pub fixture: Option<PreviewFixture>,
}

impl PreviewOptions {
    fn resolved_fixture(&self) -> PreviewFixture {
        self.fixture.clone().unwrap_or_default()
    }
}

/// Renders the skin at `scale` (0.25..=4.0, 1.0 = native size) to PNG bytes
/// using the default fixture (playing, animator frame 0).
pub fn render_preview(
    skin: &Skin,
    assets: &BTreeMap<String, Vec<u8>>,
    scale: f32,
) -> Result<Vec<u8>, String> {
    render_preview_with(skin, assets, scale, PreviewOptions::default())
}

/// Like [`render_preview`], but with a selectable playback state and animator frame.
pub fn render_preview_with(
    skin: &Skin,
    assets: &BTreeMap<String, Vec<u8>>,
    scale: f32,
    options: PreviewOptions,
) -> Result<Vec<u8>, String> {
    let (prepared, dimensions) = prepare_assets(skin, assets)?;
    let svg = build_preview_svg(skin, &prepared, &dimensions, options)?;
    rasterize_svg(&svg, scale)
}

type Dimensions = BTreeMap<String, (f32, f32)>;

fn prepare_assets(
    skin: &Skin,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<(BTreeMap<String, String>, Dimensions), String> {
    let mut prepared = BTreeMap::new();
    let mut dimensions: Dimensions = BTreeMap::new();
    for resource in skin.resources.values() {
        if prepared.contains_key(&resource.src) {
            continue;
        }
        let bytes = assets
            .get(&resource.src)
            .ok_or_else(|| format!("asset data missing for {}", resource.src))?;
        let (data_url, dims) = if resource.src.to_ascii_lowercase().ends_with(".svg") {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| format!("{}: SVG가 UTF-8이 아닙니다: {error}", resource.src))?;
            let (png, width, height) = rasterize_svg_with_size(text, 1.0)
                .map_err(|error| format!("{}: {error}", resource.src))?;
            (
                format!("data:image/png;base64,{}", STANDARD.encode(png)),
                Some((width, height)),
            )
        } else {
            (
                format!(
                    "data:{};base64,{}",
                    crate::mime_for_path(&resource.src),
                    STANDARD.encode(bytes)
                ),
                raster_dimensions(bytes),
            )
        };
        if let Some(dims) = dims {
            dimensions.insert(resource.src.clone(), dims);
        }
        prepared.insert(resource.src.clone(), data_url);
    }
    Ok((prepared, dimensions))
}

fn raster_dimensions(bytes: &[u8]) -> Option<(f32, f32)> {
    // PNG: signature + IHDR width/height.
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if width > 0 && height > 0 {
            return Some((width as f32, height as f32));
        }
    }
    // GIF: logical screen width/height (little-endian).
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]);
        let height = u16::from_le_bytes([bytes[8], bytes[9]]);
        if width > 0 && height > 0 {
            return Some((width as f32, height as f32));
        }
    }
    None
}

fn rasterize_svg(svg: &str, scale: f32) -> Result<Vec<u8>, String> {
    rasterize_svg_with_size(svg, scale).map(|(png, _, _)| png)
}

fn rasterize_svg_with_size(svg: &str, scale: f32) -> Result<(Vec<u8>, f32, f32), String> {
    let options = resvg::usvg::Options::default();
    let font_resolver = resvg::usvg::FontdbResolver::system();
    let resolvers = resvg::usvg::Resolvers {
        font: &font_resolver,
        ..resvg::usvg::Resolvers::default()
    };
    let tree = resvg::usvg::Tree::from_str(svg, &options, &resolvers)
        .map_err(|error| format!("SVG 파싱 실패: {error}"))?;
    let scale = if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let size = tree.size();
    let width = ((size.width() * scale).round() as u32).max(1);
    let height = ((size.height() * scale).round() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| "preview pixmap 생성 실패".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let png = pixmap
        .encode_png()
        .map_err(|error| format!("PNG 인코딩 실패: {error}"))?;
    Ok((png, size.width(), size.height()))
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn css_color(skin: &Skin, token: Option<&str>, fallback: &str) -> String {
    match token {
        Some(token) => skin
            .theme
            .colors
            .get(token)
            .cloned()
            .unwrap_or_else(|| fallback.to_string()),
        None => fallback.to_string(),
    }
}

fn asset_for<'a>(
    skin: &Skin,
    assets: &'a BTreeMap<String, String>,
    key: &str,
) -> Option<&'a str> {
    skin.resources
        .get(key)
        .and_then(|resource| assets.get(&resource.src))
        .map(String::as_str)
}

// ---- Preview fixtures ----
fn preview_text(name: &str, state: PreviewState, fixture: &PreviewFixture) -> String {
    match state {
        PreviewState::Playing | PreviewState::Paused => match name {
            "track.title" => fixture.title.clone(),
            "track.artist" => fixture.artist.clone(),
            "track.album" => fixture.album.clone(),
            "track.fileName" => fixture.file_name.clone(),
            "track.format" => fixture
                .file_name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_uppercase())
                .unwrap_or_default(),
            "track.path" => fixture.path.clone(),
            "player.status" => {
                if state == PreviewState::Playing {
                    "playing".to_string()
                } else {
                    "paused".to_string()
                }
            }
            "player.positionText" => PreviewFixture::format_time(fixture.position_ms),
            "player.durationText" => PreviewFixture::format_time(fixture.duration_ms),
            "player.statusLabel" => {
                if state == PreviewState::Playing {
                    "재생 중".to_string()
                } else {
                    "일시정지".to_string()
                }
            }
            "player.volumeText" => format!("{}", (fixture.volume * 100.0).round() as i32),
            "track.artistAlbum" => {
                if fixture.album.is_empty() {
                    fixture.artist.clone()
                } else {
                    format!("{} • {}", fixture.artist, fixture.album)
                }
            }
            "track.location" => fixture.file_name.clone(),
            _ => String::new(),
        },
        // Stopped: no current track, so bound track texts are empty (fallbacks show).
        PreviewState::Stopped => match name {
            "player.status" => "stopped".to_string(),
            "player.statusLabel" => "대기".to_string(),
            "player.volumeText" => format!("{}", (fixture.volume * 100.0).round() as i32),
            "player.positionText" | "player.durationText" => "0:00".to_string(),
            _ => String::new(),
        },
    }
}

fn preview_number(name: &str, state: PreviewState, fixture: &PreviewFixture) -> f32 {
    match (state, name) {
        (_, "player.volume") => fixture.volume,
        (_, "player.queueLength") => fixture.queue_length as f32,
        (PreviewState::Stopped, _) => 0.0,
        (_, "player.positionMs") => fixture.position_ms as f32,
        (_, "player.durationMs") => fixture.duration_ms as f32,
        _ => 0.0,
    }
}

fn preview_bool(name: &str, state: PreviewState) -> bool {
    match name {
        "player.libraryHidden" | "player.playlistHidden" | "player.eqOpen" | "player.replayGainActive" => false,
        "player.hasTrack" => !matches!(state, PreviewState::Stopped),
        _ => match state {
            PreviewState::Playing => name == "player.playing",
            PreviewState::Paused => name == "player.paused",
            PreviewState::Stopped => name == "player.stopped",
        },
    }
}

struct FontSpec {
    weight: u32,
    size: f32,
    family: String,
}

fn parse_font(shorthand: Option<&str>) -> FontSpec {
    let raw = shorthand
        .unwrap_or("500 13px 'Segoe UI', sans-serif")
        .trim();
    let mut spec = FontSpec {
        weight: 500,
        size: 13.0,
        family: "'Segoe UI', sans-serif".to_string(),
    };
    if let Some(px_index) = raw.find("px") {
        let before = raw[..px_index].trim();
        let tokens: Vec<&str> = before.split_whitespace().collect();
        if let Some(last) = tokens.last() {
            if let Ok(size) = last.parse::<f32>() {
                spec.size = size.clamp(1.0, 500.0);
            }
        }
        for token in tokens.iter().rev().skip(1) {
            if let Ok(weight) = token.parse::<u32>() {
                if (100..=900).contains(&weight) {
                    spec.weight = weight;
                }
                break;
            }
        }
        let after = raw[px_index + 2..].trim();
        if !after.is_empty() {
            spec.family = after.trim_start_matches('/').trim().to_string();
        }
    }
    spec
}

fn letter_spacing_px(raw: &str, font_size: f32) -> Option<f32> {
    let trimmed = raw.trim();
    if let Some(value) = trimmed.strip_suffix("em") {
        return value
            .trim()
            .parse::<f32>()
            .ok()
            .map(|multiplier| multiplier * font_size);
    }
    if let Some(value) = trimmed.strip_suffix("px") {
        return value.trim().parse::<f32>().ok();
    }
    trimmed.parse::<f32>().ok()
}

fn push_clipped(
    body: &mut String,
    defs: &mut String,
    clip_id: &str,
    rect: [f32; 4],
    radius: f32,
    opacity: f32,
    content: &str,
) {
    let opacity = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let _ = write!(
        defs,
        "<clipPath id=\"{clip_id}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\"/></clipPath>",
        rect[0], rect[1], rect[2], rect[3], radius.max(0.0)
    );
    let _ = write!(
        body,
        "<g clip-path=\"url(#{clip_id})\" opacity=\"{opacity:.3}\">{content}</g>"
    );
}

fn render_elements(
    elements: &[Element],
    id_prefix: &str,
    skin: &Skin,
    assets: &BTreeMap<String, String>,
    dimensions: &Dimensions,
    defs: &mut String,
    body: &mut String,
    options: &PreviewOptions,
    fixture: &PreviewFixture,
) {
    for (index, element) in elements.iter().enumerate() {
        render_element(
            element,
            index,
            id_prefix,
            skin,
            assets,
            dimensions,
            defs,
            body,
            options,
            fixture,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_element(
    element: &Element,
    index: usize,
    id_prefix: &str,
    skin: &Skin,
    assets: &BTreeMap<String, String>,
    dimensions: &Dimensions,
    defs: &mut String,
    body: &mut String,
    options: &PreviewOptions,
    fixture: &PreviewFixture,
) {
    let clip_id = format!("{id_prefix}clip{index}");
    match element {
            Element::Image(item) => {
                if let Some(binding) = item.visible_when.as_deref() {
                    if !preview_bool(binding, options.state) {
                        return;
                    }
                }
                let mut content = String::new();
                let source_src = item
                    .resource
                    .as_deref()
                    .and_then(|key| skin.resources.get(key))
                    .map(|resource| resource.src.as_str());
                let source_url = item
                    .resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let mut drew_nine_slice = false;

                if let (Some(src_path), Some(data_url), Some(inset)) =
                    (source_src, source_url, item.inset)
                {
                    if let Some(&(source_w, source_h)) = dimensions.get(src_path) {
                        let [left, top, right, bottom] = inset;
                        let [rx, ry, rw, rh] = item.rect;
                        if left >= 0.0
                            && top >= 0.0
                            && right >= 0.0
                            && bottom >= 0.0
                            && left + right < source_w
                            && top + bottom < source_h
                            && left + right < rw
                            && top + bottom < rh
                        {
                            let src_x = [
                                (0.0, left),
                                (left, source_w - left - right),
                                (source_w - right, right),
                            ];
                            let src_y = [
                                (0.0, top),
                                (top, source_h - top - bottom),
                                (source_h - bottom, bottom),
                            ];
                            let dst_x = [
                                (rx, left),
                                (rx + left, rw - left - right),
                                (rx + rw - right, right),
                            ];
                            let dst_y = [
                                (ry, top),
                                (ry + top, rh - top - bottom),
                                (ry + rh - bottom, bottom),
                            ];
                            for (row, &(sy, sh)) in src_y.iter().enumerate() {
                                for (col, &(sx, sw)) in src_x.iter().enumerate() {
                                    let (dx, dw) = dst_x[col];
                                    let (dy, dh) = dst_y[row];
                                    if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
                                        continue;
                                    }
                                    let scale_x = dw / sw;
                                    let scale_y = dh / sh;
                                    let full_w = source_w * scale_x;
                                    let full_h = source_h * scale_y;
                                    let img_x = dx - sx * scale_x;
                                    let img_y = dy - sy * scale_y;
                                    let piece_clip = format!("slice{id_prefix}{index}_{row}_{col}");
                                    let _ = write!(
                                        defs,
                                        "<clipPath id=\"{piece_clip}\"><rect x=\"{dx}\" y=\"{dy}\" width=\"{dw}\" height=\"{dh}\"/></clipPath>"
                                    );
                                    let _ = write!(
                                        content,
                                        "<g clip-path=\"url(#{piece_clip})\"><image x=\"{img_x}\" y=\"{img_y}\" width=\"{full_w}\" height=\"{full_h}\" preserveAspectRatio=\"none\" href=\"{data_url}\"/></g>"
                                    );
                                }
                            }
                            drew_nine_slice = true;
                        }
                    }
                }

                if !drew_nine_slice {
                    if let Some(src) = source_url {
                        let _ = write!(
                            content,
                            "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{src}\"/>",
                            item.rect[0], item.rect[1], item.rect[2], item.rect[3]
                        );
                    } else if let Some(color) = item
                        .color_playing
                        .as_deref()
                        .filter(|_| matches!(options.state, PreviewState::Playing))
                        .or_else(|| {
                            item.color_paused
                                .as_deref()
                                .filter(|_| matches!(options.state, PreviewState::Paused))
                        })
                        .or(item.color.as_deref())
                    {
                        let _ = write!(
                            content,
                            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"/>",
                            item.rect[0],
                            item.rect[1],
                            item.rect[2],
                            item.rect[3],
                            xml_escape(&css_color(skin, Some(color), "#000000"))
                        );
                    }
                }
                push_clipped(
                    body,
                    defs,
                    &clip_id,
                    item.rect,
                    item.radius.unwrap_or(0.0),
                    item.opacity.unwrap_or(1.0),
                    &content,
                );
            }
            Element::Text(item) => {
                let style = item.style.clone().unwrap_or_default();
                let raw = item
                    .bind
                    .as_deref()
                    .map(|name| preview_text(name, options.state, fixture))
                    .unwrap_or_default();
                let mut text = if !raw.is_empty() {
                    raw
                } else {
                    item.fallback
                        .clone()
                        .or_else(|| item.text.clone())
                        .unwrap_or_default()
                };
                if style.uppercase.unwrap_or(false) {
                    text = text.to_uppercase();
                }
                let font = parse_font(
                    style
                        .font
                        .as_deref()
                        .and_then(|token| skin.theme.fonts.get(token))
                        .map(String::as_str),
                );
                let fill = css_color(skin, style.color.as_deref(), "#e9eef5");
                let (x, anchor) = match style.align.unwrap_or(TextAlign::Left) {
                    TextAlign::Left => (item.rect[0], "start"),
                    TextAlign::Center => (item.rect[0] + item.rect[2] / 2.0, "middle"),
                    TextAlign::Right => (item.rect[0] + item.rect[2], "end"),
                };
                let baseline = item.rect[1] + item.rect[3] / 2.0 + font.size * 0.35;
                let mut attrs = format!(
                    "x=\"{x}\" y=\"{baseline}\" font-family=\"{}\" font-size=\"{}\" font-weight=\"{}\" fill=\"{}\" text-anchor=\"{anchor}\"",
                    xml_escape(&font.family),
                    font.size,
                    font.weight,
                    xml_escape(&fill)
                );
                if let Some(spacing) = style
                    .letter_spacing
                    .as_deref()
                    .and_then(|raw| letter_spacing_px(raw, font.size))
                {
                    let _ = write!(attrs, " letter-spacing=\"{spacing}\"");
                }
                let content = format!("<text {attrs}>{}</text>", xml_escape(&text));
                push_clipped(
                    body,
                    defs,
                    &clip_id,
                    item.rect,
                    0.0,
                    style.opacity.unwrap_or(1.0),
                    &content,
                );
            }
            Element::Button(item) => {
                let disabled = item
                    .disabled_when
                    .as_deref()
                    .is_some_and(|name| preview_bool(name, options.state));
                let mut key = item.resource.as_str();
                let mut opacity = 1.0;
                if disabled {
                    if let Some(resource) = item.disabled_resource.as_deref() {
                        key = resource;
                    } else {
                        opacity = 0.32;
                    }
                } else if let Some(alternate) = &item.alternate {
                    if preview_bool(&alternate.when, options.state) {
                        key = alternate.resource.as_str();
                    }
                }
                if let Some(src) = asset_for(skin, assets, key) {
                    let content = format!(
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid meet\" href=\"{src}\"/>",
                        item.rect[0], item.rect[1], item.rect[2], item.rect[3]
                    );
                    let _ = write!(body, "<g opacity=\"{opacity:.3}\">{content}</g>");
                }
            }
            Element::Slider(item) | Element::SeekBar(item) => {
                let max = item
                    .max_bind
                    .as_deref()
                    .map(|name| preview_number(name, options.state, fixture))
                    .unwrap_or_else(|| if item.action == "player.seek" { 0.0 } else { 1.0 });
                let value = preview_number(&item.bind, options.state, fixture);
                let ratio = if max > 0.0 {
                    (value / max).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let style = item.style.clone().unwrap_or_default();
                let track_color = css_color(skin, style.track_color.as_deref(), "#2a3644");
                let fill_color = css_color(skin, style.fill_color.as_deref(), "#ffa42b");
                let thumb_color = css_color(skin, style.thumb_color.as_deref(), "#ffffff");
                let track_height = style
                    .track_height
                    .unwrap_or_else(|| item.rect[3].min(6.0))
                    .max(1.0);
                let track_y = item.rect[1] + (item.rect[3] - track_height) / 2.0;
                let track_src = style
                    .track_resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let fill_src = style
                    .fill_resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let thumb_src = style
                    .thumb_resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let fill_y = if track_src.is_some() { item.rect[1] } else { track_y };
                let fill_height = if track_src.is_some() { item.rect[3] } else { track_height };
                let mut content = String::new();
                if let Some(src) = track_src {
                    let _ = write!(
                        content,
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{}\"/>",
                        item.rect[0],
                        item.rect[1],
                        item.rect[2],
                        item.rect[3],
                        xml_escape(src)
                    );
                } else {
                    let _ = write!(
                        content,
                        "<rect x=\"{}\" y=\"{track_y}\" width=\"{}\" height=\"{track_height}\" rx=\"{}\" fill=\"{}\"/>",
                        item.rect[0], item.rect[2],
                        track_height / 2.0,
                        xml_escape(&track_color)
                    );
                }
                let fill_width = item.rect[2] * ratio;
                if fill_width > 0.0 {
                    if let Some(src) = fill_src {
                        let clip = format!("fillClip{id_prefix}{index}");
                        let _ = write!(
                            defs,
                            "<clipPath id=\"{clip}\"><rect x=\"{}\" y=\"{fill_y}\" width=\"{fill_width}\" height=\"{fill_height}\"/></clipPath>",
                            item.rect[0]
                        );
                        let _ = write!(
                            content,
                            "<g clip-path=\"url(#{clip})\"><image x=\"{}\" y=\"{fill_y}\" width=\"{}\" height=\"{fill_height}\" preserveAspectRatio=\"none\" href=\"{}\"/></g>",
                            item.rect[0],
                            item.rect[2],
                            xml_escape(src)
                        );
                    } else if track_src.is_none() {
                        let _ = write!(
                            content,
                            "<rect x=\"{}\" y=\"{track_y}\" width=\"{fill_width}\" height=\"{track_height}\" rx=\"{}\" fill=\"{}\"/>",
                            item.rect[0],
                            track_height / 2.0,
                            xml_escape(&fill_color)
                        );
                    }
                }
                if let Some(src) = thumb_src {
                    let thumb = style.thumb_size.unwrap_or(item.rect[3]).max(1.0);
                    let cx = item.rect[0] + item.rect[2] * ratio;
                    let cy = item.rect[1] + item.rect[3] / 2.0;
                    let _ = write!(
                        content,
                        "<image x=\"{:.2}\" y=\"{:.2}\" width=\"{thumb:.2}\" height=\"{thumb:.2}\" preserveAspectRatio=\"xMidYMid meet\" href=\"{}\"/>",
                        cx - thumb / 2.0,
                        cy - thumb / 2.0,
                        xml_escape(src)
                    );
                } else if let Some(thumb) = style.thumb_size {
                    if thumb > 0.0 {
                        let cx = item.rect[0] + fill_width;
                        let cy = item.rect[1] + item.rect[3] / 2.0;
                        let _ = write!(
                            content,
                            "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"{}\"/>",
                            thumb / 2.0,
                            xml_escape(&thumb_color)
                        );
                    }
                }
                let _ = write!(body, "<g>{content}</g>");
            }
            Element::Knob(item) => {
                let max = item
                    .max_bind
                    .as_deref()
                    .map(|name| preview_number(name, options.state, fixture))
                    .unwrap_or_else(|| if item.action == "player.seek" { 0.0 } else { 1.0 });
                let value = preview_number(&item.bind, options.state, fixture);
                let ratio = if max > 0.0 {
                    (value / max).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let style = item.style.clone().unwrap_or_default();
                let track_color = css_color(skin, style.track_color.as_deref(), "#2a3644");
                let fill_color = css_color(skin, style.fill_color.as_deref(), "#ffa42b");
                let thumb_color = css_color(skin, style.thumb_color.as_deref(), "#e9eef5");
                let size = item.rect[2].min(item.rect[3]).max(2.0);
                let cx = item.rect[0] + item.rect[2] * 0.5;
                let cy = item.rect[1] + item.rect[3] * 0.5;
                let radius = size * 0.5;
                let ring = style.track_height.unwrap_or((size * 0.12).max(3.0)).clamp(1.0, radius * 0.4);
                let arc_r = (radius - ring * 0.5).max(1.0);
                let cap_r = (arc_r - ring * 1.05).max(1.0);
                let arc = |sweep: f32| -> String {
                    let start = 135.0_f32.to_radians();
                    let end = (135.0 + 270.0 * sweep).to_radians();
                    let x1 = cx + arc_r * start.cos();
                    let y1 = cy + arc_r * start.sin();
                    let x2 = cx + arc_r * end.cos();
                    let y2 = cy + arc_r * end.sin();
                    let large = if sweep * 270.0 > 180.0 { 1 } else { 0 };
                    format!("M {x1:.2} {y1:.2} A {arc_r:.2} {arc_r:.2} 0 {large} 1 {x2:.2} {y2:.2}")
                };
                let track_src = style
                    .track_resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let cap_src = style
                    .cap_resource
                    .as_deref()
                    .and_then(|key| asset_for(skin, assets, key));
                let mut content = String::new();
                if let Some(src) = track_src {
                    let _ = write!(
                        content,
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid meet\" href=\"{}\"/>",
                        item.rect[0],
                        item.rect[1],
                        item.rect[2],
                        item.rect[3],
                        xml_escape(src)
                    );
                }
                let _ = write!(
                    content,
                    "<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{ring:.2}\" stroke-linecap=\"round\"/>",
                    arc(1.0),
                    xml_escape(&track_color)
                );
                if ratio > 0.001 {
                    let _ = write!(
                        content,
                        "<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{ring:.2}\" stroke-linecap=\"round\"/>",
                        arc(ratio),
                        xml_escape(&fill_color)
                    );
                }
                if let Some(src) = cap_src {
                    let clip = format!("knobCap{id_prefix}{index}");
                    let _ = write!(
                        defs,
                        "<clipPath id=\"{clip}\"><circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{cap_r:.2}\"/></clipPath>"
                    );
                    let _ = write!(
                        content,
                        "<g clip-path=\"url(#{clip})\"><image x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" preserveAspectRatio=\"xMidYMid slice\" href=\"{}\"/></g>\
                         <circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{cap_r:.2}\" fill=\"none\" stroke=\"rgba(0,0,0,0.42)\" stroke-width=\"2\"/>",
                        cx - cap_r,
                        cy - cap_r,
                        cap_r * 2.0,
                        cap_r * 2.0,
                        xml_escape(src)
                    );
                } else {
                    let _ = write!(
                        content,
                        "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{cap_r:.2}\" fill=\"{}\" stroke=\"rgba(0,0,0,0.42)\" stroke-width=\"2\"/>\
                         <circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{:.2}\" fill=\"rgba(255,255,255,0.18)\"/>",
                        xml_escape(&thumb_color),
                        (cap_r - 3.0).max(0.0)
                    );
                }
                let deg = (135.0 + 270.0 * ratio).to_radians();
                let x1 = cx + deg.cos() * cap_r * 0.25;
                let y1 = cy + deg.sin() * cap_r * 0.25;
                let x2 = cx + deg.cos() * cap_r * 0.72;
                let y2 = cy + deg.sin() * cap_r * 0.72;
                let _ = write!(
                    content,
                    "<line x1=\"{x1:.2}\" y1=\"{y1:.2}\" x2=\"{x2:.2}\" y2=\"{y2:.2}\" stroke=\"{}\" stroke-width=\"{:.2}\" stroke-linecap=\"round\"/>\
                     <circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{:.2}\" fill=\"{}\"/>",
                    xml_escape(&fill_color),
                    (ring * 0.42).max(1.5),
                    (ring * 0.32).max(1.5),
                    xml_escape(&fill_color)
                );
                let _ = write!(body, "<g>{content}</g>");
            }
            Element::CoverArt(item) => {
                let radius = item.radius.unwrap_or(0.0);
                let cx = item.rect[0] + item.rect[2] * 0.5;
                let cy = item.rect[1] + item.rect[3] * 0.5;
                let r = item.rect[2].min(item.rect[3]) * 0.24;
                let content = if matches!(item.placeholder, Some(CoverPlaceholder::Vinyl)) {
                    let disc = item.rect[2].min(item.rect[3]) * 0.5;
                    format!(
                        "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{disc}\" fill=\"#171d24\" stroke=\"#2a3440\" stroke-width=\"1\"/>\
                         <circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"#0d1115\"/>\
                         <circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"#ff8a1f\"/>\
                         <text x=\"{cx}\" y=\"{}\" text-anchor=\"middle\" font-family=\"monospace\" font-weight=\"800\" font-size=\"{}\" fill=\"#1a1208\">M</text>",
                        disc * 0.88,
                        disc * 0.36,
                        cy + disc * 0.15,
                        disc * 0.34
                    )
                } else {
                    format!(
                        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{radius}\" fill=\"url(#coverGrad)\" stroke=\"#2e3a48\" stroke-width=\"1\"/>\
                     <circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"#10161d\" opacity=\"0.85\"/>\
                     <circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"#ffa42b\"/>\
                     <circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\" fill=\"#141b24\"/>",
                        item.rect[0],
                        item.rect[1],
                        item.rect[2],
                        item.rect[3],
                        r * 1.5,
                        r * 0.62,
                        r * 0.18
                    )
                };
                push_clipped(
                    body,
                    defs,
                    &clip_id,
                    item.rect,
                    0.0,
                    1.0,
                    &content,
                );
            }
            Element::Spectrum(item) => {
                let bars = item.bars.unwrap_or(24).clamp(8, 64);
                let style = item.style.clone().unwrap_or_default();
                let low = css_color(skin, style.low_color.as_deref(), "#ff6a00");
                let high = css_color(skin, style.high_color.as_deref(), "#ffe6b0");
                let gap = style.gap.unwrap_or(2.0).max(0.0);
                let gradient_id = format!("specGrad{id_prefix}{index}");
                let _ = write!(
                    defs,
                    "<linearGradient id=\"{gradient_id}\" x1=\"0\" y1=\"1\" x2=\"0\" y2=\"0\">\
                     <stop offset=\"0\" stop-color=\"{}\"/><stop offset=\"1\" stop-color=\"{}\"/></linearGradient>",
                    xml_escape(&low),
                    xml_escape(&high)
                );
                let bar_width = (item.rect[2] - gap * (bars as f32 - 1.0)) / bars as f32;
                if bar_width > 0.0 {
                    let mut content = String::new();
                    for bar in 0..bars {
                        let f = bar as f32;
                        let level = (0.28
                            + 0.62
                                * ((f * 1.7 + 0.6).sin().abs() * (f * 0.53 + 1.1).cos().abs()))
                        .clamp(0.0, 1.0);
                        let height = (item.rect[3] * level).max(2.0);
                        let x = item.rect[0] + f * (bar_width + gap);
                        let y = item.rect[1] + item.rect[3] - height;
                        let radius = (bar_width / 2.0).min(2.5);
                        let _ = write!(
                            content,
                            "<rect x=\"{x}\" y=\"{y}\" width=\"{bar_width}\" height=\"{height}\" rx=\"{radius}\" fill=\"url(#{gradient_id})\"/>"
                        );
                    }
                    let _ = write!(body, "<g>{content}</g>");
                }
            }
            Element::VuMeter(item) => {
                let segments = item.segments.unwrap_or(12).clamp(4, 32) as usize;
                let channel_count = match item.channels.unwrap_or_default() {
                    MeterChannels::Mono => 1usize,
                    MeterChannels::Stereo => 2usize,
                };
                let horizontal = matches!(
                    item.orientation.unwrap_or_default(),
                    MeterOrientation::Horizontal
                );
                let style = item.style.clone().unwrap_or_default();
                let low = css_color(skin, style.low_color.as_deref(), "#56d98b");
                let mid = css_color(skin, style.mid_color.as_deref(), "#ffd166");
                let high = css_color(skin, style.high_color.as_deref(), "#ff5c5c");
                let off = css_color(skin, style.off_color.as_deref(), "rgba(255,255,255,0.10)");
                let gap = style.gap.unwrap_or(2.0).max(0.0);
                let levels = match options.state {
                    PreviewState::Playing => [0.90f32, 0.66f32],
                    _ => [0.0f32, 0.0f32],
                };
                let low_cut = (segments as f32 * 0.60).ceil() as usize;
                let high_cut = (segments as f32 * 0.85).ceil() as usize;
                let segment_color = |index: usize| -> &str {
                    if index < low_cut {
                        &low
                    } else if index < high_cut {
                        &mid
                    } else {
                        &high
                    }
                };
                let mut content = String::new();
                if horizontal {
                    let row_h =
                        ((item.rect[3] - gap * (channel_count as f32 - 1.0)) / channel_count as f32)
                            .max(0.5);
                    let seg_w =
                        ((item.rect[2] - gap * (segments as f32 - 1.0)) / segments as f32).max(0.5);
                    let radius = (seg_w.min(row_h) / 2.0).min(2.0);
                    for ch in 0..channel_count {
                        let level = if channel_count == 1 {
                            (levels[0] + levels[1]) * 0.5
                        } else {
                            levels[ch]
                        };
                        let lit = ((level.clamp(0.0, 1.0) * segments as f32).round() as usize)
                            .min(segments);
                        let y = item.rect[1] + ch as f32 * (row_h + gap);
                        for index in 0..segments {
                            let x = item.rect[0] + index as f32 * (seg_w + gap);
                            let fill = if index < lit {
                                segment_color(index)
                            } else {
                                &off
                            };
                            let _ = write!(
                                content,
                                "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{seg_w:.2}\" height=\"{row_h:.2}\" rx=\"{radius:.2}\" fill=\"{}\"/>",
                                xml_escape(fill)
                            );
                        }
                    }
                } else {
                    let col_w =
                        ((item.rect[2] - gap * (channel_count as f32 - 1.0)) / channel_count as f32)
                            .max(0.5);
                    let seg_h =
                        ((item.rect[3] - gap * (segments as f32 - 1.0)) / segments as f32).max(0.5);
                    let radius = (col_w.min(seg_h) / 2.0).min(2.0);
                    for ch in 0..channel_count {
                        let level = if channel_count == 1 {
                            (levels[0] + levels[1]) * 0.5
                        } else {
                            levels[ch]
                        };
                        let lit = ((level.clamp(0.0, 1.0) * segments as f32).round() as usize)
                            .min(segments);
                        let x = item.rect[0] + ch as f32 * (col_w + gap);
                        for index in 0..segments {
                            let y = item.rect[1]
                                + (segments - 1 - index) as f32 * (seg_h + gap);
                            let fill = if index < lit {
                                segment_color(index)
                            } else {
                                &off
                            };
                            let _ = write!(
                                content,
                                "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{col_w:.2}\" height=\"{seg_h:.2}\" rx=\"{radius:.2}\" fill=\"{}\"/>",
                                xml_escape(fill)
                            );
                        }
                    }
                }
                let _ = write!(body, "<g>{content}</g>");
            }
            Element::Animator(item) => {
                if let Some(src) = asset_for(skin, assets, &item.resource) {
                    let frames = item.frames.clamp(2, 64) as usize;
                    // Global frame index modulo this widget's frame count; the strip is
                    // shifted left so the chosen frame sits inside the clip rect.
                    let frame = options.frame % frames;
                    let strip_width = item.rect[2] * frames as f32;
                    let image_x = item.rect[0] - frame as f32 * item.rect[2];
                    let content = format!(
                        "<image x=\"{image_x}\" y=\"{}\" width=\"{strip_width}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{src}\"/>",
                        item.rect[1], item.rect[3]
                    );
                    push_clipped(
                        body,
                        defs,
                        &clip_id,
                        item.rect,
                        0.0,
                        1.0,
                        &content,
                    );
                }
            }
            Element::Container(item) => {
                let mut children = String::new();
                render_elements(
                    &item.children,
                    &format!("{id_prefix}c{index}_"),
                    skin,
                    assets,
                    dimensions,
                    defs,
                    &mut children,
                    options,
                    fixture,
                );
                let (x, y) = (item.rect[0], item.rect[1]);
                if item.clip.unwrap_or(true) {
                    let box_clip = format!("{id_prefix}box{index}");
                    let radius = item.radius.unwrap_or(0.0).max(0.0);
                    let _ = write!(
                        defs,
                        "<clipPath id=\"{box_clip}\"><rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" rx=\"{radius}\"/></clipPath>",
                        item.rect[2], item.rect[3]
                    );
                    let _ = write!(
                        body,
                        "<g transform=\"translate({x} {y})\"><g clip-path=\"url(#{box_clip})\">{children}</g></g>"
                    );
                } else {
                    let _ = write!(
                        body,
                        "<g transform=\"translate({x} {y})\">{children}</g>"
                    );
                }
            }
        }
    }

fn build_preview_svg(
    skin: &Skin,
    assets: &BTreeMap<String, String>,
    dimensions: &Dimensions,
    options: PreviewOptions,
) -> Result<String, String> {
    let mut defs = String::from(
        "<linearGradient id=\"coverGrad\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\
         <stop offset=\"0\" stop-color=\"#223041\"/><stop offset=\"0.55\" stop-color=\"#16202b\"/>\
         <stop offset=\"1\" stop-color=\"#1a1410\"/></linearGradient>",
    );
    let fixture = options.resolved_fixture();
    let mut body = String::new();
    render_elements(
        &skin.elements,
        "",
        skin,
        assets,
        dimensions,
        &mut defs,
        &mut body,
        &options,
        &fixture,
    );

    let width = skin.size.width;
    let height = skin.size.height;
    let shaped_body = wrap_with_shape(skin, assets, width, height, &mut defs, &body)?;
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
         <defs>{defs}</defs>{shaped_body}</svg>"
    ))
}

/// Applies the skin's window shape to the offline preview: `clipPath` for
/// analytic shapes, or an SVG `<mask>` using the mask resource's alpha for
/// arbitrary masks (outside pixels stay transparent in the PNG).
fn wrap_with_shape(
    skin: &Skin,
    assets: &BTreeMap<String, String>,
    width: f32,
    height: f32,
    defs: &mut String,
    body: &str,
) -> Result<String, String> {
    match &skin.shape {
        None => Ok(body.to_string()),
        Some(SkinShape::Ellipse) => {
            let _ = write!(
                defs,
                "<clipPath id=\"skinShapeClip\"><ellipse cx=\"{:.2}\" cy=\"{:.2}\" rx=\"{:.2}\" ry=\"{:.2}\"/></clipPath>",
                width / 2.0,
                height / 2.0,
                width / 2.0,
                height / 2.0
            );
            Ok(format!("<g clip-path=\"url(#skinShapeClip)\">{body}</g>"))
        }
        Some(SkinShape::RoundedRect { radius }) => {
            let r = radius.max(0.0).min(width.min(height) / 2.0);
            let _ = write!(
                defs,
                "<clipPath id=\"skinShapeClip\"><rect x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" rx=\"{r}\"/></clipPath>"
            );
            Ok(format!("<g clip-path=\"url(#skinShapeClip)\">{body}</g>"))
        }
        Some(SkinShape::Polygon { points }) => {
            let points_attr = points
                .iter()
                .map(|[x, y]| format!("{:.2},{:.2}", x * width, y * height))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = write!(
                defs,
                "<clipPath id=\"skinShapeClip\"><polygon points=\"{points_attr}\"/></clipPath>"
            );
            Ok(format!("<g clip-path=\"url(#skinShapeClip)\">{body}</g>"))
        }
        Some(SkinShape::Mask { resource }) => {
            let Some(entry) = skin.resources.get(resource) else {
                return Ok(body.to_string());
            };
            let Some(src) = assets.get(&entry.src) else {
                return Ok(body.to_string());
            };
            let _ = write!(
                defs,
                "<mask id=\"skinShapeMask\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" style=\"mask-type:alpha\">\
                 <image x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" preserveAspectRatio=\"none\" href=\"{}\"/></mask>",
                xml_escape(src)
            );
            Ok(format!("<g mask=\"url(#skinShapeMask)\">{body}</g>"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_skin() -> Skin {
        let source = r##"{
          "formatVersion": 1, "id": "fixture-text", "name": "Fixture Text",
          "size": { "width": 320, "height": 120 },
          "theme": {
            "colors": { "bg": "#101010", "text": "#ffffff" },
            "fonts": { "body": "500 13px 'Segoe UI', sans-serif" }
          },
          "resources": {},
          "elements": [
            { "type": "Image", "id": "bg", "rect": [0, 0, 320, 120], "color": "bg" },
            { "type": "Text", "id": "title", "rect": [8, 6, 300, 18], "bind": "track.title", "style": { "font": "body", "color": "text" } },
            { "type": "Text", "id": "artist", "rect": [8, 26, 300, 16], "bind": "track.artist", "style": { "font": "body", "color": "text" } },
            { "type": "Text", "id": "status", "rect": [8, 44, 300, 16], "bind": "player.status", "style": { "font": "body", "color": "text" } },
            { "type": "Text", "id": "pos", "rect": [8, 62, 120, 16], "bind": "player.positionText", "style": { "font": "body", "color": "text" } },
            { "type": "Text", "id": "dur", "rect": [140, 62, 120, 16], "bind": "player.durationText", "style": { "font": "body", "color": "text" } },
            { "type": "Slider", "id": "seek", "rect": [8, 86, 300, 12], "bind": "player.positionMs",
              "maxBind": "player.durationMs", "action": "player.seek" }
          ]
        }"##;
        crate::validate_skin(source, None).expect("fixture text skin validates")
    }

    #[test]
    fn custom_fixture_controls_bound_text_and_numbers() {
        let skin = fixture_skin();
        let none: BTreeMap<String, String> = BTreeMap::new();
        let no_dims: Dimensions = BTreeMap::new();

        // Default fixture keeps the built-in demo values.
        let default_svg = build_preview_svg(&skin, &none, &no_dims, PreviewOptions::default())
            .expect("default svg");
        assert!(default_svg.contains(">Midnight Drive<"), "default title: {default_svg}");
        assert!(default_svg.contains(">1:07<"));
        assert!(default_svg.contains(">3:45<"));

        // Custom fixture flows into text bindings (escaped), status and time formatting.
        let custom = PreviewFixture {
            title: "Custom <Track> & Co".to_string(),
            artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            file_name: "custom.flac".to_string(),
            path: "D:/Music/custom.flac".to_string(),
            duration_ms: 240_000,
            position_ms: 125_000,
            volume: 0.25,
            queue_length: 3,
        };
        let options = PreviewOptions {
            state: PreviewState::Paused,
            frame: 0,
            fixture: Some(custom.clone()),
        };
        let svg = build_preview_svg(&skin, &none, &no_dims, options.clone()).expect("custom svg");
        assert!(svg.contains(">Custom &lt;Track&gt; &amp; Co<"), "escaped custom title: {svg}");
        assert!(svg.contains(">Test Artist<"));
        assert!(svg.contains(">paused<"));
        assert!(svg.contains(">2:05<"), "custom position 125000ms -> 2:05");
        assert!(svg.contains(">4:00<"), "custom duration 240000ms -> 4:00");
        assert!(!svg.contains("Midnight Drive"));
        // The seek slider fill follows position/duration = 125/240 of 300px = 156.25.
        assert!(svg.contains("width=\"156.25\""), "seek fill width: {svg}");

        // Volume/queue numbers come from the fixture too.
        let fixture = options.resolved_fixture();
        assert_eq!(preview_number("player.volume", PreviewState::Playing, &fixture), 0.25);
        assert_eq!(preview_number("player.queueLength", PreviewState::Playing, &fixture), 3.0);
        assert_eq!(preview_number("player.positionMs", PreviewState::Stopped, &fixture), 0.0);

        // Stopped has no current track: custom track text is not shown, status is stopped.
        let stopped = build_preview_svg(
            &skin,
            &none,
            &no_dims,
            PreviewOptions {
                state: PreviewState::Stopped,
                frame: 0,
                fixture: Some(custom),
            },
        )
        .expect("stopped svg");
        assert!(stopped.contains(">stopped<"));
        assert!(stopped.contains(">0:00<"));
        assert!(!stopped.contains("Custom"), "stopped hides track bindings");
    }

    #[test]
    fn fixture_time_formatting() {
        assert_eq!(PreviewFixture::format_time(0), "0:00");
        assert_eq!(PreviewFixture::format_time(67_000), "1:07");
        assert_eq!(PreviewFixture::format_time(125_999), "2:05");
        assert_eq!(PreviewFixture::format_time(3_600_000), "60:00");
    }
}
