//! Declarative skin support for the GPUI prototype.
//!
//! Loads the same `skins/<id>/skin.json` bundles as the Tauri app through
//! `app-core`/`skin-core`, decodes the skin resources (SVG/PNG/JPEG/...) into
//! GPUI images once, and evaluates the skin's text/boolean/number bindings.
//! The actual element painting lives in `ui.rs` so buttons and sliders can
//! call back into `MomsoryApp`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use app_core::{AppCore, PlaybackStatus, PlayerState};
use gpui_kit::{Hsla, Image, ImageFormat, rgb};
use image::ImageEncoder as _;
use skin_core::{Skin, TextAlign};

pub struct LoadedSkin {
    pub bundle: app_core::SkinBundle,
    pub images: HashMap<String, Arc<Image>>,
    svg_sources: HashMap<String, Vec<u8>>,
    generated: RefCell<HashMap<(String, [u32; 4], u32, u32), Arc<Image>>>,
}

/// Decoded raster pixels (straight RGBA8) of one skin resource, used as the
/// source for 9-slice (`Image.inset`) compositing. SVGs are rasterized at 1x
/// into the same representation.
struct RasterSource {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl RasterSource {
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
        let (width, height) = decoded.dimensions();
        (width > 0 && height > 0).then(|| Self {
            width,
            height,
            rgba: decoded.into_raw(),
        })
    }

    fn from_pixmap(pixmap: &resvg::tiny_skia::Pixmap) -> Option<Self> {
        let width = pixmap.width();
        let height = pixmap.height();
        if width == 0 || height == 0 {
            return None;
        }
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for pixel in pixmap.pixels() {
            let color = pixel.demultiply();
            rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
        }
        Some(Self {
            width,
            height,
            rgba,
        })
    }
}

impl LoadedSkin {
    /// Decodes every referenced resource of a bundle into GPUI images.
    /// Used both for the active skin and the Skin Maker preview (draft +
    /// editor-owned assets, so replaced resources show up live).
    pub fn from_bundle(bundle: app_core::SkinBundle) -> LoadedSkin {
        let mut images = HashMap::new();
        let mut svg_sources = HashMap::new();
        for (key, resource) in &bundle.skin.resources {
            let Some(url) = bundle.assets.get(&resource.src) else {
                continue;
            };
            let Ok(bytes) = skin_core::decode_data_url(url) else {
                continue;
            };
            let Some(format) = data_url_format(url, &bytes) else {
                continue;
            };
            if format == ImageFormat::Svg {
                svg_sources.insert(key.clone(), bytes.clone());
                // Rasterize SVGs at 2x so skins stay crisp when the stage is wider
                // than the authored size (GPUI's own SVG path is fixed at 1x).
                if let Some(pixmap) = svg_pixmap(&bytes, 2.0) {
                    if let Ok(png) = pixmap.encode_png() {
                        images.insert(
                            key.clone(),
                            Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                        );
                        continue;
                    }
                }
            }
            images.insert(key.clone(), Arc::new(Image::from_bytes(format, bytes)));
        }
        LoadedSkin {
            bundle,
            images,
            svg_sources,
            generated: RefCell::new(HashMap::new()),
        }
    }

    /// Builds (and caches) a crisp 9-slice composite for `Image.inset`
    /// resources: corners keep their source pixel size, edges/center stretch.
    /// Works for SVG (rasterized at 1x) and raster resources (PNG/JPEG/WebP/
    /// GIF/BMP/…, decoded with the `image` crate).
    pub fn nine_slice_image(
        &self,
        key: &str,
        inset: [f32; 4],
        target_width: f32,
        target_height: f32,
    ) -> Option<Arc<Image>> {
        let width = target_width.round().max(1.0) as u32;
        let height = target_height.round().max(1.0) as u32;
        let rounded = inset.map(|value| value.max(0.0).round() as u32);
        let cache_key = (key.to_string(), rounded, width, height);
        if let Some(image) = self.generated.borrow().get(&cache_key) {
            return Some(image.clone());
        }
        let source = if let Some(svg) = self.svg_sources.get(key) {
            RasterSource::from_pixmap(&svg_pixmap(svg, 1.0)?)?
        } else {
            RasterSource::from_bytes(&self.images.get(key)?.bytes)?
        };
        let rgba = nine_slice_rgba(&source, inset, width, height)?;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .ok()?;
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, png));
        self.generated.borrow_mut().insert(cache_key, image.clone());
        Some(image)
    }
}

/// 9-slice compositing: the four corner regions map 1:1 (in source pixels)
/// to the same-sized corners of the target, edges stretch along one axis and
/// the center stretches along both (clamped to half the target when the
/// target is smaller than the insets, mirroring the web `border-image` box).
fn nine_slice_rgba(
    source: &RasterSource,
    inset: [f32; 4],
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let source_width = source.width;
    let source_height = source.height;
    if source_width == 0
        || source_height == 0
        || width == 0
        || height == 0
        || source.rgba.len() != source_width as usize * source_height as usize * 4
    {
        return None;
    }
    let [left, top, right, bottom] = inset.map(|value| value.max(0.0).round() as u32);
    let clamp_inset = |start: u32, end: u32, total: u32| -> (u32, u32) {
        let start = start.min(total.saturating_sub(1));
        let end = end.min(total.saturating_sub(1).saturating_sub(start));
        (start, end)
    };
    let (src_left, src_right) = clamp_inset(left, right, source_width);
    let (src_top, src_bottom) = clamp_inset(top, bottom, source_height);
    let (dst_left, dst_right) = (src_left.min(width / 2), src_right.min(width / 2));
    let (dst_top, dst_bottom) = (src_top.min(height / 2), src_bottom.min(height / 2));

    let map_axis = |position: u32,
                    total: u32,
                    src_start: u32,
                    src_end: u32,
                    src_total: u32,
                    dst_start: u32,
                    dst_end: u32|
     -> u32 {
        let center = position as f32 + 0.5;
        let total_f = total as f32;
        let source_pos = if center < dst_start as f32 {
            center * src_start as f32 / dst_start.max(1) as f32
        } else if center > (total.saturating_sub(dst_end)) as f32 && dst_end > 0 {
            let from_end = total_f - center;
            src_total as f32 - from_end * src_end as f32 / dst_end as f32
        } else {
            let dst_middle = (total.saturating_sub(dst_start + dst_end)) as f32;
            let source_middle = src_total.saturating_sub(src_start + src_end) as f32;
            let ratio = if dst_middle > 0.0 {
                (center - dst_start as f32) / dst_middle
            } else {
                0.0
            };
            src_start as f32 + ratio * source_middle
        };
        source_pos
            .floor()
            .clamp(0.0, (src_total.saturating_sub(1)) as f32) as u32
    };

    let mut out = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        let sy = map_axis(
            y,
            height,
            src_top,
            src_bottom,
            source_height,
            dst_top,
            dst_bottom,
        );
        for x in 0..width {
            let sx = map_axis(
                x,
                width,
                src_left,
                src_right,
                source_width,
                dst_left,
                dst_right,
            );
            let source_index = ((sy * source_width + sx) * 4) as usize;
            let target_index = ((y * width + x) * 4) as usize;
            out[target_index..target_index + 4]
                .copy_from_slice(&source.rgba[source_index..source_index + 4]);
        }
    }
    Some(out)
}

fn svg_pixmap(svg: &[u8], scale: f32) -> Option<resvg::tiny_skia::Pixmap> {
    let text = std::str::from_utf8(svg).ok()?;
    let options = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_str(text, &options, &resolvers).ok()?;
    let size = tree.size();
    let width = ((size.width() * scale).round() as u32).max(1);
    let height = ((size.height() * scale).round() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// Loads the active skin (or the Modern template when the active skin is the
/// built-in `"default"` UI) and pre-decodes every referenced resource.
pub fn load_skin(core: &AppCore) -> Result<LoadedSkin, String> {
    let state = core.state();
    let bundle = if state.active_skin == "default" {
        core.get_skin_bundle_for("modern")?
            .ok_or_else(|| "Modern 템플릿 스킨을 찾을 수 없습니다".to_string())?
    } else {
        match core.get_skin_bundle()? {
            Some(bundle) => bundle,
            None => core
                .get_skin_bundle_for("modern")?
                .ok_or_else(|| "Modern 템플릿 스킨을 찾을 수 없습니다".to_string())?,
        }
    };

    Ok(LoadedSkin::from_bundle(bundle))
}

pub fn data_url_format(url: &str, bytes: &[u8]) -> Option<ImageFormat> {
    let head = bytes.trim_ascii_start();
    if url.starts_with("data:image/svg") || head.starts_with(b"<svg") || head.starts_with(b"<?xml")
    {
        return Some(ImageFormat::Svg);
    }
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 4 && &bytes[..4] == b"GIF8" {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(ImageFormat::Bmp);
    }
    None
}

/// Parses `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)` and `rgba(...)`.
/// Polygon (in the knob's 0..100 viewBox space, centered at 50,50) for a thick
/// round-capped circular arc: an annular sector swept from `start_deg` through
/// `sweep_deg` (positive = clockwise on screen). The GPUI knob painter fills it
/// and adds end-cap circles to match the web `SkinKnob` SVG stroke.
pub fn knob_ring_polygon(
    radius: f32,
    width: f32,
    start_deg: f32,
    sweep_deg: f32,
) -> Vec<(f32, f32)> {
    let half = width / 2.0;
    let outer = (radius + half).max(0.1);
    let inner = (radius - half).max(0.05);
    let steps = ((sweep_deg.abs() / 3.0).ceil() as usize).max(2);
    let mut points = Vec::with_capacity(steps * 2 + 2);
    for step in 0..=steps {
        let angle = (start_deg + sweep_deg * step as f32 / steps as f32).to_radians();
        points.push((50.0 + outer * angle.cos(), 50.0 + outer * angle.sin()));
    }
    for step in (0..=steps).rev() {
        let angle = (start_deg + sweep_deg * step as f32 / steps as f32).to_radians();
        points.push((50.0 + inner * angle.cos(), 50.0 + inner * angle.sin()));
    }
    points
}

/// Points of a filled circle in the knob viewBox space.
pub fn knob_circle_polygon(cx: f32, cy: f32, radius: f32) -> Vec<(f32, f32)> {
    let segments = 28usize;
    (0..segments)
        .map(|index| {
            let angle = std::f32::consts::TAU * index as f32 / segments as f32;
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect()
}

/// Quad of a line segment with the given width; round end caps are added as
/// circles by the caller.
pub fn knob_line_quad(x1: f32, y1: f32, x2: f32, y2: f32, width: f32) -> [(f32, f32); 4] {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let length = (dx * dx + dy * dy).sqrt().max(0.0001);
    let nx = -dy / length * width / 2.0;
    let ny = dx / length * width / 2.0;
    [
        (x1 + nx, y1 + ny),
        (x2 + nx, y2 + ny),
        (x2 - nx, y2 - ny),
        (x1 - nx, y1 - ny),
    ]
}

/// Distance between two knob viewBox points.
#[cfg(test)]
pub fn knob_distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Angle (degrees, screen clockwise from +x) of a knob viewBox point around
/// the center (50,50); handy for tests.
#[cfg(test)]
pub fn knob_point_angle(point: (f32, f32)) -> f32 {
    (point.1 - 50.0)
        .atan2(point.0 - 50.0)
        .to_degrees()
        .rem_euclid(360.0)
}

pub fn parse_css_color(value: &str) -> Option<Hsla> {
    let trimmed = value.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return match hex.len() {
            3 | 4 => {
                let mut channels = [0u8; 4];
                channels[3] = 255;
                for (index, ch) in hex.chars().enumerate() {
                    let digit = ch.to_digit(16)? as u8;
                    let expanded = digit * 16 + digit;
                    if index < 3 {
                        channels[index] = expanded;
                    } else {
                        channels[3] = expanded;
                    }
                }
                Some(
                    Hsla::from(rgb(((channels[0] as u32) << 16)
                        | ((channels[1] as u32) << 8)
                        | channels[2] as u32))
                    .opacity(channels[3] as f32 / 255.0),
                )
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let alpha = if hex.len() == 8 {
                    u8::from_str_radix(&hex[6..8], 16).ok()? as f32 / 255.0
                } else {
                    1.0
                };
                Some(
                    Hsla::from(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
                        .opacity(alpha),
                )
            }
            _ => None,
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', ' ', '/'])
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 3 {
            return None;
        }
        let channel = |raw: &str| -> Option<u32> {
            let value: f32 = raw.trim().parse().ok()?;
            Some(value.clamp(0.0, 255.0).round() as u32)
        };
        let r = channel(parts[0])?;
        let g = channel(parts[1])?;
        let b = channel(parts[2])?;
        let alpha = if parts.len() >= 4 {
            parts[3].trim().parse::<f32>().ok()?.clamp(0.0, 1.0)
        } else {
            1.0
        };
        return Some(Hsla::from(rgb((r << 16) | (g << 8) | b)).opacity(alpha));
    }
    None
}

/// Resolves a theme color token (or a literal CSS color) to an [`Hsla`].
pub fn resolve_color(skin: &Skin, token: Option<&str>, fallback: Hsla) -> Hsla {
    let Some(token) = token else {
        return fallback;
    };
    if let Some(value) = skin
        .theme
        .colors
        .get(token)
        .and_then(|value| parse_css_color(value))
    {
        return value;
    }
    parse_css_color(token).unwrap_or(fallback)
}

#[derive(Debug, Clone)]
pub struct FontSpec {
    pub weight: f32,
    pub size: f32,
    pub family: String,
}

/// Parses a CSS font shorthand from `theme.fonts` (`"700 26px 'Segoe UI', ..."`).
pub fn parse_font(shorthand: Option<&str>) -> FontSpec {
    let raw = shorthand
        .unwrap_or("500 13px 'Segoe UI', sans-serif")
        .trim();
    let mut spec = FontSpec {
        weight: 500.0,
        size: 13.0,
        family: "Segoe UI".to_string(),
    };
    if let Some(px_index) = raw.find("px") {
        let before = &raw[..px_index];
        let tokens: Vec<&str> = before.split_whitespace().collect();
        if let Some(last) = tokens.last() {
            if let Ok(size) = last.parse::<f32>() {
                spec.size = size.clamp(4.0, 400.0);
            }
        }
        for token in tokens.iter().rev().skip(1) {
            if let Ok(weight) = token.parse::<f32>() {
                if (100.0..=900.0).contains(&weight) {
                    spec.weight = weight;
                }
                break;
            }
        }
        let after = raw[px_index + 2..].trim().trim_start_matches('/').trim();
        if let Some(first) = after.split(',').next() {
            let family = first
                .trim()
                .trim_matches('\'')
                .trim_matches('"')
                .trim()
                .to_string();
            if !family.is_empty() {
                spec.family = family;
            }
        }
    }
    spec
}

pub fn lerp_color(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let amount = amount.clamp(0.0, 1.0);
    Hsla {
        h: from.h + (to.h - from.h) * amount,
        s: from.s + (to.s - from.s) * amount,
        l: from.l + (to.l - from.l) * amount,
        a: from.a + (to.a - from.a) * amount,
    }
}

pub fn format_time(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes}:{seconds:02}")
}

pub fn eval_text_binding(
    name: &str,
    state: &PlayerState,
    position_ms: u64,
    duration_ms: u64,
) -> String {
    let track = state.current_track.as_ref();
    match name {
        "track.title" => track.map(|track| track.title.clone()).unwrap_or_default(),
        "track.artist" => track
            .and_then(|track| track.artist.clone())
            .unwrap_or_default(),
        "track.album" => track
            .and_then(|track| track.album.clone())
            .unwrap_or_default(),
        "track.fileName" => track
            .map(|track| track.file_name.clone())
            .unwrap_or_default(),
        "track.path" => track.map(|track| track.path.clone()).unwrap_or_default(),
        "track.format" => track
            .map(|track| {
                track
                    .file_name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_uppercase())
                    .unwrap_or_default()
            })
            .unwrap_or_default(),
        "track.artistAlbum" => match track {
            Some(track) => {
                let artist = track
                    .artist
                    .clone()
                    .unwrap_or_else(|| "알 수 없는 아티스트".to_string());
                match &track.album {
                    Some(album) if !album.is_empty() => format!("{artist} • {album}"),
                    _ => artist,
                }
            }
            None => String::new(),
        },
        "track.location" => match track {
            Some(track) => {
                let parts: Vec<&str> = track.relative_path.split('/').collect();
                let (file, folders) = match parts.split_last() {
                    Some((file, folders)) => (*file, folders),
                    None => ("", &[][..]),
                };
                if folders.is_empty() {
                    file.to_string()
                } else {
                    format!("{}/{}", folders.join(" / "), file)
                }
            }
            None => String::new(),
        },
        "player.status" => match state.status {
            PlaybackStatus::Playing => "playing".to_string(),
            PlaybackStatus::Paused => "paused".to_string(),
            PlaybackStatus::Stopped => "stopped".to_string(),
        },
        "player.statusLabel" => match state.status {
            PlaybackStatus::Playing => "재생 중".to_string(),
            PlaybackStatus::Paused => "일시정지".to_string(),
            PlaybackStatus::Stopped => {
                if track.is_some() {
                    "정지".to_string()
                } else {
                    "대기".to_string()
                }
            }
        },
        "player.positionText" => format_time(position_ms),
        "player.durationText" => format_time(duration_ms),
        "player.volumeText" => format!("{}", (state.volume * 100.0).round() as i32),
        _ => String::new(),
    }
}

pub fn eval_bool_binding(
    name: &str,
    state: &PlayerState,
    library_hidden: bool,
    playlist_hidden: bool,
    eq_open: bool,
) -> bool {
    match name {
        "player.playing" => state.status == PlaybackStatus::Playing,
        "player.paused" => state.status == PlaybackStatus::Paused,
        "player.stopped" => state.status == PlaybackStatus::Stopped,
        "player.queueEmpty" => state.queue.is_empty(),
        "player.shuffle" => state.shuffle,
        "player.eqEnabled" => state.eq_enabled,
        "player.repeatActive" => state.repeat_mode != app_core::RepeatMode::Off,
        "player.repeatOne" => state.repeat_mode == app_core::RepeatMode::One,
        "player.libraryHidden" => library_hidden,
        "player.playlistHidden" => playlist_hidden,
        "player.eqOpen" => eq_open,
        "player.replayGainActive" => state.replay_gain != app_core::ReplayGainMode::Off,
        "player.hasTrack" => state.current_track.is_some(),
        _ => false,
    }
}

pub fn text_align_of(align: Option<TextAlign>) -> gpui_kit::TextAlign {
    match align.unwrap_or(TextAlign::Left) {
        TextAlign::Left => gpui_kit::TextAlign::Left,
        TextAlign::Center => gpui_kit::TextAlign::Center,
        TextAlign::Right => gpui_kit::TextAlign::Right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_colors_and_font_shorthands_parse_like_the_web_runtime() {
        assert_eq!(parse_css_color("#ffaa00"), Some(Hsla::from(rgb(0xffaa00))));
        assert_eq!(parse_css_color("#f80"), Some(Hsla::from(rgb(0xff8800))));
        assert_eq!(
            parse_css_color("#11223380").map(|color| color.a > 0.49 && color.a < 0.51),
            Some(true)
        );
        let rgba = parse_css_color("rgba(255, 0, 0, 0.5)").expect("rgba color");
        assert!((rgba.a - 0.5).abs() < 0.01);
        assert_eq!(parse_css_color("not-a-color"), None);

        let font = parse_font(Some("700 26px 'Segoe UI', 'Malgun Gothic', sans-serif"));
        assert_eq!(font.weight, 700.0);
        assert_eq!(font.size, 26.0);
        assert_eq!(font.family, "Segoe UI");
        let default = parse_font(None);
        assert_eq!((default.weight, default.size), (500.0, 13.0));
    }

    #[test]
    fn skin_time_format_and_text_bindings_match_the_web_runtime() {
        assert_eq!(format_time(225_000), "3:45");
        assert_eq!(format_time(61_000), "1:01");
        assert_eq!(format_time(0), "0:00");
        assert_eq!(format_time(3_599_000), "59:59");
    }
    fn source_color(x: u32, y: u32) -> [u8; 4] {
        [
            x as u8 * 50 + 1,
            y as u8 * 60 + 2,
            100 + (x + y * 4) as u8,
            255,
        ]
    }

    fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        rgba[index..index + 4].try_into().unwrap()
    }

    #[test]
    fn raster_nine_slice_keeps_corners_and_stretches_edges_and_center() {
        let mut rgba = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                rgba.extend_from_slice(&source_color(x, y));
            }
        }
        let source = RasterSource {
            width: 4,
            height: 4,
            rgba,
        };
        // 4×4 source with 1px corners → 8×6 target: corners keep source pixels,
        // edges stretch one axis, the 2×2 center stretches over 6×4.
        let out = nine_slice_rgba(&source, [1.0, 1.0, 1.0, 1.0], 8, 6).expect("9-slice");
        assert_eq!(pixel_at(&out, 8, 0, 0), source_color(0, 0));
        assert_eq!(pixel_at(&out, 8, 7, 0), source_color(3, 0));
        assert_eq!(pixel_at(&out, 8, 0, 5), source_color(0, 3));
        assert_eq!(pixel_at(&out, 8, 7, 5), source_color(3, 3));
        // Top edge never samples the corner columns.
        for x in 1..=6 {
            let color = pixel_at(&out, 8, x, 0);
            assert_eq!(color[1], source_color(0, 0)[1], "edge row y=0 at x={x}");
            assert!(
                color == source_color(1, 0) || color == source_color(2, 0),
                "top edge x={x} sampled {color:?}"
            );
        }
        // Left edge stretches vertically over the middle source rows.
        for y in 1..=4 {
            let color = pixel_at(&out, 8, 0, y);
            assert!(color == source_color(0, 1) || color == source_color(0, 2));
        }
        // Center stretches both axes.
        assert_eq!(pixel_at(&out, 8, 1, 1), source_color(1, 1));
        assert_eq!(pixel_at(&out, 8, 6, 4), source_color(2, 2));
        assert!(
            pixel_at(&out, 8, 4, 2) == source_color(1, 1)
                || pixel_at(&out, 8, 4, 2) == source_color(1, 2)
                || pixel_at(&out, 8, 4, 2) == source_color(2, 1)
                || pixel_at(&out, 8, 4, 2) == source_color(2, 2)
        );

        // A target smaller than its insets clamps corners to half the box and
        // shows only the four source corners (no center, no overlap).
        let tiny = nine_slice_rgba(&source, [1.0, 1.0, 1.0, 1.0], 2, 2).expect("tiny");
        assert_eq!(pixel_at(&tiny, 2, 0, 0), source_color(0, 0));
        assert_eq!(pixel_at(&tiny, 2, 1, 0), source_color(3, 0));
        assert_eq!(pixel_at(&tiny, 2, 0, 1), source_color(0, 3));
        assert_eq!(pixel_at(&tiny, 2, 1, 1), source_color(3, 3));

        // Zero insets stretch the whole source image to the target.
        let stretched = nine_slice_rgba(&source, [0.0; 4], 8, 8).expect("stretch");
        assert_eq!(pixel_at(&stretched, 8, 0, 0), source_color(0, 0));
        assert_eq!(pixel_at(&stretched, 8, 7, 7), source_color(3, 3));

        // Degenerate targets are rejected instead of panicking.
        assert!(nine_slice_rgba(&source, [1.0; 4], 0, 5).is_none());
    }

    #[test]
    fn raster_source_decodes_png_bytes_for_nine_slice() {
        let mut png = Vec::new();
        let pixels = [
            10u8, 20, 30, 255, 40, 50, 60, 128, 70, 80, 90, 255, 100, 110, 120, 0,
        ];
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&pixels, 2, 2, image::ExtendedColorType::Rgba8)
            .expect("encode png");
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
        let source = RasterSource::from_bytes(&png).expect("decode raster source");
        assert_eq!((source.width, source.height), (2, 2));
        assert_eq!(pixel_at(&source.rgba, 2, 0, 0), [10, 20, 30, 255]);
        assert_eq!(pixel_at(&source.rgba, 2, 1, 0), [40, 50, 60, 128]);
        assert_eq!(pixel_at(&source.rgba, 2, 1, 1), [100, 110, 120, 0]);
        assert!(RasterSource::from_bytes(b"not an image").is_none());
    }

    #[test]
    fn knob_polygons_match_the_web_knob_geometry() {
        // Full 270-degree track ring: outer radius = radius + width/2,
        // inner = radius - width/2, swept from 135deg clockwise.
        let ring = knob_ring_polygon(30.0, 6.0, 135.0, 270.0);
        assert_eq!(ring.len() % 2, 0);
        let first = ring[0];
        assert!((knob_distance(first, (50.0, 50.0)) - 33.0).abs() < 0.01);
        assert!((knob_point_angle(first) - 135.0).abs() < 0.6);
        let mid = ring[ring.len() / 4];
        assert!((knob_distance(mid, (50.0, 50.0)) - 33.0).abs() < 0.01);
        assert!((knob_point_angle(mid) - 270.0).abs() < 0.6);
        let last_outer = ring[ring.len() / 2 - 1];
        assert!((knob_point_angle(last_outer) - 45.0).abs() < 0.6);
        let last_inner = *ring.last().unwrap();
        assert!((knob_distance(last_inner, (50.0, 50.0)) - 27.0).abs() < 0.01);
        // Partial fill arcs never produce an inner radius below zero.
        let tiny = knob_ring_polygon(2.0, 10.0, 135.0, 1.0);
        assert!(tiny.iter().all(|(x, y)| x.is_finite() && y.is_finite()));

        let circle = knob_circle_polygon(50.0, 50.0, 12.0);
        assert_eq!(circle.len(), 28);
        for point in circle {
            assert!((knob_distance(point, (50.0, 50.0)) - 12.0).abs() < 0.01);
        }

        // Indicator line quad keeps the requested width at both ends.
        let quad = knob_line_quad(50.0, 40.0, 50.0, 60.0, 4.0);
        assert_eq!(
            quad,
            [(48.0, 40.0), (48.0, 60.0), (52.0, 60.0), (52.0, 40.0)]
        );
        assert!((knob_distance(quad[0], quad[3]) - 4.0).abs() < 0.001);
        assert!((knob_distance(quad[1], quad[2]) - 4.0).abs() < 0.001);
    }
}
