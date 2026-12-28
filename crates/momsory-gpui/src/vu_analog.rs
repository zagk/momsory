//! Native analog VU meter support for the built-in `vumeter` plugin.
//!
//! `app-core` loads AIMP VU meter skins (built-in `meter1`/`meter2` ZIPs plus
//! `plugins/vumeter/*.zip` / folders) into a [`VuMeterSkinBundle`] whose PNG
//! layers are `data:image/png;base64,…` URLs. This module decodes those
//! layers for GPUI, reproduces the web `VuMeterAnalog` AIMP ballistics
//! (piecewise angle mapping + attack/release smoothing) and pre-rotates the
//! needle pixmap into a GPU-ready [`RenderImage`] only when its quantized
//! angle changes (the rotated image is capped at
//! [`NEEDLE_MAX_DIMENSION`] px on its long side and regenerated at most every
//! [`NEEDLE_ROTATE_INTERVAL_MS`] ms, so the UI thread stays responsive in
//! debug builds while needles still swing while music plays).

use std::sync::Arc;
use std::time::{Duration, Instant};

use app_core::{
    VuMeterSkinBundle, VuMeterSkinInfo, VuMeterSkinsResponse, VuPanelBundle, VuPanelConfig,
};
use gpui_kit::{Image, ImageFormat, RenderImage};
use resvg::tiny_skia::Pixmap;

/// Stage aspect of dual-panel AIMP skins in the "slot" fit (matches the web
/// `VuMeterAnalog` 1280 / 405 stage box; the two 900×570 panels are ~640×405).
pub const DUAL_STAGE_WIDTH: f32 = 1280.0;
pub const DUAL_STAGE_HEIGHT: f32 = 405.0;
/// Angle bucket size for needle rasterization: 0.5° (2 buckets per degree).
pub const NEEDLE_BUCKETS_PER_DEGREE: f32 = 2.0;
/// Long-side pixel cap of the pre-rotated needle image.
pub const NEEDLE_MAX_DIMENSION: f32 = 512.0;
/// Minimum interval between needle re-rasterizations.
pub const NEEDLE_ROTATE_INTERVAL_MS: u64 = 50;

/// Engine RMS levels are normalized to -48 dB (0) .. 0 dB (1).
pub fn level_to_db(level: f32) -> f32 {
    let clamped = level.clamp(0.0, 1.0);
    if clamped <= 1e-5 {
        f32::NEG_INFINITY
    } else {
        clamped * 48.0 - 48.0
    }
}

/// Piecewise-linear AIMP angle mapping: dB level → needle angle (0° = up,
/// positive = clockwise). Levels outside `[min_level, max_level]` clamp to the
/// ends (same as the web `targetAngle`).
pub fn target_angle(db: f32, config: &VuPanelConfig) -> f32 {
    if db <= config.zero_level {
        let span = config.zero_level - config.min_level;
        if config.zero_level > config.min_level && span > 0.0 {
            let t = ((db - config.min_level) / span).clamp(0.0, 1.0);
            return config.min_angle + t * (config.zero_angle - config.min_angle);
        }
        config.min_angle
    } else {
        let span = config.max_level - config.zero_level;
        if span > 0.0 {
            let t = ((db - config.zero_level) / span).clamp(0.0, 1.0);
            return config.zero_angle + t * (config.max_angle - config.zero_angle);
        }
        config.max_angle
    }
}

/// One AIMP-style smoothing step (normalized to 60 fps frames, factor clamped
/// to 0.01..0.6 like the web component). `mobility_positive` is used while
/// the needle rises, `mobility_negative` while it falls; zero / negative
/// mobility falls back to the web defaults 0.08 / 0.03.
pub fn step_angle(current: f32, target: f32, config: &VuPanelConfig, frame: f32) -> f32 {
    let raising = target > current;
    let mobility = if raising {
        if config.mobility_positive > 0.0 {
            config.mobility_positive
        } else {
            0.08
        }
    } else if config.mobility_negative > 0.0 {
        config.mobility_negative
    } else {
        0.03
    };
    let factor = (mobility * frame).clamp(0.01, 0.6);
    current + (target - current) * factor
}

fn quantize_angle(angle: f32) -> i32 {
    (angle * NEEDLE_BUCKETS_PER_DEGREE).round() as i32
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn decode_layer(url: &str, what: &str) -> Result<Vec<u8>, String> {
    skin_core::decode_data_url(url).map_err(|error| format!("VU {what} PNG 디코딩 실패: {error}"))
}

fn layer_image(bytes: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

/// Rotates the premultiplied needle pixmap around `(pivot_x, pivot_y)` (image
/// pixel coordinates) clockwise by `angle_deg` and returns straight-alpha
/// BGRA bytes for a GPUI [`RenderImage`], downscaled so the long side is at
/// most [`NEEDLE_MAX_DIMENSION`] pixels.
pub fn rotate_needle_bgra(
    source: &Pixmap,
    angle_deg: f32,
    pivot_x: f32,
    pivot_y: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    let source_width = source.width();
    let source_height = source.height();
    if source_width == 0 || source_height == 0 {
        return None;
    }
    let scale = (NEEDLE_MAX_DIMENSION / source_width.max(source_height) as f32).min(1.0);
    let width = ((source_width as f32 * scale).round() as u32).max(1);
    let height = ((source_height as f32 * scale).round() as u32).max(1);
    let theta = angle_deg.to_radians();
    let (sin, cos) = theta.sin_cos();
    let pivot_target_x = pivot_x * scale;
    let pivot_target_y = pivot_y * scale;
    let inv_scale = 1.0 / scale;
    let src_width = source_width as i32;
    let src_height = source_height as i32;
    let src_pixels = source.pixels();
    let mut out = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        let dy = y as f32 + 0.5 - pivot_target_y;
        let row_base = y as usize * width as usize * 4;
        for x in 0..width {
            let dx = x as f32 + 0.5 - pivot_target_x;
            // Inverse rotation: where does this target pixel come from?
            let sx = (dx * cos + dy * sin) * inv_scale + pivot_x - 0.5;
            let sy = (-dx * sin + dy * cos) * inv_scale + pivot_y - 0.5;
            if sx < -1.0 || sy < -1.0 || sx > source_width as f32 || sy > source_height as f32 {
                continue;
            }
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let (w00, w10, w01, w11) = (
                (1.0 - fx) * (1.0 - fy),
                fx * (1.0 - fy),
                (1.0 - fx) * fy,
                fx * fy,
            );
            let mut red = 0.0f32;
            let mut green = 0.0f32;
            let mut blue = 0.0f32;
            let mut alpha = 0.0f32;
            if x0 >= 0 && x0 < src_width && y0 >= 0 && y0 < src_height {
                let pixel = src_pixels[y0 as usize * source_width as usize + x0 as usize];
                red += pixel.red() as f32 * w00;
                green += pixel.green() as f32 * w00;
                blue += pixel.blue() as f32 * w00;
                alpha += pixel.alpha() as f32 * w00;
            }
            if x0 + 1 >= 0 && x0 + 1 < src_width && y0 >= 0 && y0 < src_height {
                let pixel = src_pixels[y0 as usize * source_width as usize + (x0 + 1) as usize];
                red += pixel.red() as f32 * w10;
                green += pixel.green() as f32 * w10;
                blue += pixel.blue() as f32 * w10;
                alpha += pixel.alpha() as f32 * w10;
            }
            if x0 >= 0 && x0 < src_width && y0 + 1 >= 0 && y0 + 1 < src_height {
                let pixel = src_pixels[(y0 + 1) as usize * source_width as usize + x0 as usize];
                red += pixel.red() as f32 * w01;
                green += pixel.green() as f32 * w01;
                blue += pixel.blue() as f32 * w01;
                alpha += pixel.alpha() as f32 * w01;
            }
            if x0 + 1 >= 0 && x0 + 1 < src_width && y0 + 1 >= 0 && y0 + 1 < src_height {
                let pixel =
                    src_pixels[(y0 + 1) as usize * source_width as usize + (x0 + 1) as usize];
                red += pixel.red() as f32 * w11;
                green += pixel.green() as f32 * w11;
                blue += pixel.blue() as f32 * w11;
                alpha += pixel.alpha() as f32 * w11;
            }
            let alpha_u8 = alpha.round().clamp(0.0, 255.0) as u8;
            if alpha_u8 == 0 {
                continue;
            }
            let unpremultiply = |channel: f32| -> u8 {
                if alpha_u8 == 255 {
                    channel.round().clamp(0.0, 255.0) as u8
                } else {
                    (channel * 255.0 / alpha).round().clamp(0.0, 255.0) as u8
                }
            };
            let index = row_base + x as usize * 4;
            out[index] = unpremultiply(blue);
            out[index + 1] = unpremultiply(green);
            out[index + 2] = unpremultiply(red);
            out[index + 3] = alpha_u8;
        }
    }
    Some((width, height, out))
}

fn rotated_needle_image(
    source: &Pixmap,
    angle_deg: f32,
    pivot_x: f32,
    pivot_y: f32,
) -> Option<Arc<RenderImage>> {
    let (width, height, bgra) = rotate_needle_bgra(source, angle_deg, pivot_x, pivot_y)?;
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// One analog meter panel (face, needle, optional glass + AIMP config).
pub struct AnalogPanel {
    pub config: VuPanelConfig,
    pub image_width: u32,
    pub image_height: u32,
    pub face: Arc<Image>,
    pub glass: Option<Arc<Image>>,
    pub needle: Arc<RenderImage>,
    pub angle: f32,
    needle_source: Pixmap,
    bucket: i32,
}

impl AnalogPanel {
    fn from_bundle(panel: &VuPanelBundle) -> Result<Self, String> {
        let face_bytes = decode_layer(&panel.face, "face")?;
        let (width, height) =
            png_dimensions(&face_bytes).unwrap_or((panel.width.max(1), panel.height.max(1)));
        let needle_bytes = decode_layer(&panel.needle, "needle")?;
        let needle_source = Pixmap::decode_png(&needle_bytes)
            .map_err(|error| format!("VU needle PNG 파싱 실패: {error}"))?;
        let glass = match &panel.glass {
            Some(url) => Some(layer_image(decode_layer(url, "glass")?)),
            None => None,
        };
        let angle = panel.config.min_angle;
        let bucket = quantize_angle(angle);
        let needle = rotated_needle_image(
            &needle_source,
            bucket as f32 / NEEDLE_BUCKETS_PER_DEGREE,
            panel.config.pivot_point_x,
            panel.config.pivot_point_y,
        )
        .ok_or_else(|| "VU 바늘 이미지를 회전하지 못했습니다".to_string())?;
        Ok(Self {
            config: panel.config.clone(),
            image_width: width,
            image_height: height,
            face: layer_image(face_bytes),
            glass,
            needle,
            angle,
            needle_source,
            bucket,
        })
    }

    fn step(&mut self, level: f32, playing: bool, frame: f32, allow_rotate: bool) -> bool {
        let db = if playing {
            level_to_db(level)
        } else {
            f32::NEG_INFINITY
        };
        let target = target_angle(db, &self.config);
        let before = self.angle;
        let mut next = step_angle(self.angle, target, &self.config, frame);
        if (target - next).abs() < 0.02 {
            next = target;
        }
        self.angle = next;
        let mut changed = (self.angle - before).abs() > 0.0001;
        let bucket = quantize_angle(self.angle);
        if bucket != self.bucket && allow_rotate {
            if let Some(image) = rotated_needle_image(
                &self.needle_source,
                bucket as f32 / NEEDLE_BUCKETS_PER_DEGREE,
                self.config.pivot_point_x,
                self.config.pivot_point_y,
            ) {
                self.needle = image;
                self.bucket = bucket;
                changed = true;
            }
        }
        changed
    }
}

/// Loaded analog VU meter state for the active `vumeter` plugin.
pub struct AnalogVuRuntime {
    pub plugin_id: String,
    pub active_skin: String,
    pub skins: Vec<VuMeterSkinInfo>,
    pub background: Option<Arc<Image>>,
    pub background_size: Option<(u32, u32)>,
    pub single: bool,
    pub left: AnalogPanel,
    pub right: Option<AnalogPanel>,
    last_tick: Instant,
    last_rotate: Instant,
}

impl AnalogVuRuntime {
    pub fn from_response(
        plugin_id: String,
        response: VuMeterSkinsResponse,
    ) -> Result<Self, String> {
        Self::from_bundle(
            plugin_id,
            response.active_skin,
            response.skins,
            response.bundle,
            Instant::now(),
        )
    }

    pub fn from_bundle(
        plugin_id: String,
        active_skin: String,
        skins: Vec<VuMeterSkinInfo>,
        bundle: VuMeterSkinBundle,
        now: Instant,
    ) -> Result<Self, String> {
        let (background, background_size) = match &bundle.background {
            Some(url) => {
                let bytes = decode_layer(url, "background")?;
                let size = png_dimensions(&bytes);
                (Some(layer_image(bytes)), size)
            }
            None => (None, None),
        };
        let left = AnalogPanel::from_bundle(&bundle.left)?;
        let right = match &bundle.right {
            Some(panel) => Some(AnalogPanel::from_bundle(panel)?),
            None => None,
        };
        Ok(Self {
            plugin_id,
            active_skin: if active_skin.is_empty() {
                bundle.id
            } else {
                active_skin
            },
            skins,
            background,
            background_size,
            single: bundle.single,
            left,
            right,
            last_tick: now,
            last_rotate: now,
        })
    }

    /// Advances both needles for one UI tick; returns whether a needle angle
    /// (or its rasterized image) changed, so the UI can repaint. While not
    /// playing the target is the minimum angle, so needles fall back smoothly.
    pub fn tick(&mut self, levels: Option<[f32; 2]>, playing: bool, now: Instant) -> bool {
        let dt_ms = now.saturating_duration_since(self.last_tick).as_secs_f32() * 1000.0;
        self.last_tick = now;
        let frame = dt_ms.clamp(4.0, 80.0) / 16.667;
        let allow_rotate = now.saturating_duration_since(self.last_rotate)
            >= Duration::from_millis(NEEDLE_ROTATE_INTERVAL_MS);
        let left_level = levels.map(|values| values[0]).unwrap_or(0.0);
        let right_level = levels.map(|values| values[1]).unwrap_or(0.0);
        let mut changed = self.left.step(left_level, playing, frame, allow_rotate);
        if let Some(right) = self.right.as_mut() {
            changed |= right.step(right_level, playing, frame, allow_rotate);
        }
        if allow_rotate {
            self.last_rotate = now;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn meter1_config() -> VuPanelConfig {
        VuPanelConfig {
            min_angle: -45.0,
            min_level: -20.0,
            zero_angle: 25.0,
            zero_level: 0.0,
            max_angle: 45.0,
            max_level: 3.0,
            pivot_point_x: 467.0,
            pivot_point_y: 550.0,
            mobility_negative: 0.03,
            mobility_positive: 0.08,
        }
    }

    fn png_data_url(width: u32, height: u32, pixels: &[(u32, u32, [u8; 4])]) -> String {
        let mut pixmap = Pixmap::new(width, height).expect("pixmap");
        for &(x, y, [r, g, b, a]) in pixels {
            let color = resvg::tiny_skia::PremultipliedColorU8::from_rgba(
                (r as u16 * a as u16 / 255) as u8,
                (g as u16 * a as u16 / 255) as u8,
                (b as u16 * a as u16 / 255) as u8,
                a,
            )
            .expect("premultiplied color");
            *pixmap
                .pixels_mut()
                .get_mut(y as usize * width as usize + x as usize)
                .expect("pixel in bounds") = color;
        }
        let png = pixmap.encode_png().expect("encode png");
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        )
    }

    fn stub_panel(width: u32, height: u32, pivot_x: f32, pivot_y: f32) -> VuPanelBundle {
        let face = png_data_url(width, height, &[(0, 0, [20, 30, 40, 255])]);
        let needle = png_data_url(
            width,
            height,
            &[(width / 2, height / 3, [240, 240, 240, 255])],
        );
        VuPanelBundle {
            face,
            needle,
            glass: None,
            width,
            height,
            config: VuPanelConfig {
                pivot_point_x: pivot_x,
                pivot_point_y: pivot_y,
                ..meter1_config()
            },
        }
    }

    fn stub_bundle(single: bool) -> VuMeterSkinBundle {
        let (width, height) = if single { (64, 64) } else { (64, 40) };
        let left = stub_panel(width, height, width as f32 / 2.0, height as f32 - 2.0);
        VuMeterSkinBundle {
            id: "stub".to_string(),
            name: "Stub".to_string(),
            background: Some(png_data_url(1280, 800, &[(0, 0, [8, 9, 10, 255])])),
            left: left.clone(),
            right: if single { None } else { Some(left) },
            single,
        }
    }

    fn stub_response() -> VuMeterSkinsResponse {
        VuMeterSkinsResponse {
            skins: vec![VuMeterSkinInfo {
                id: "stub".to_string(),
                name: "Stub".to_string(),
                built_in: false,
            }],
            active_skin: "stub".to_string(),
            bundle: stub_bundle(false),
        }
    }

    #[test]
    fn angle_mapping_matches_the_aimp_piecewise_curve() {
        let config = meter1_config();
        assert!(level_to_db(0.0).is_infinite() && level_to_db(0.0).is_sign_negative());
        assert!((level_to_db(1.0) - 0.0).abs() < 0.001);
        assert!((level_to_db(0.5) + 24.0).abs() < 0.001);
        // Below / at min level clamp to min angle; zero level → zero angle.
        assert_eq!(target_angle(f32::NEG_INFINITY, &config), -45.0);
        assert_eq!(target_angle(-25.0, &config), -45.0);
        assert_eq!(target_angle(-20.0, &config), -45.0);
        assert!((target_angle(-10.0, &config) + 10.0).abs() < 0.001);
        assert!((target_angle(0.0, &config) - 25.0).abs() < 0.001);
        assert!((target_angle(1.5, &config) - 35.0).abs() < 0.001);
        assert!((target_angle(3.0, &config) - 45.0).abs() < 0.001);
        assert!((target_angle(9.0, &config) - 45.0).abs() < 0.001);
        // Reversed AIMP config (AEG-style start at +49.5°, zero -23°).
        let reversed = VuPanelConfig {
            min_angle: 49.5,
            zero_angle: -23.0,
            max_angle: -47.4,
            ..config
        };
        assert_eq!(target_angle(-48.0, &reversed), 49.5);
        assert_eq!(target_angle(0.0, &reversed), -23.0);
        assert_eq!(target_angle(3.0, &reversed), -47.4);
    }

    #[test]
    fn smoothing_uses_positive_and_negative_mobility_defaults() {
        let config = meter1_config();
        // Rising: factor = 0.08, falling: factor = 0.03.
        let risen = step_angle(-45.0, 25.0, &config, 1.0);
        assert!((risen - (-45.0 + 70.0 * 0.08)).abs() < 0.001);
        let fallen = step_angle(25.0, -45.0, &config, 1.0);
        assert!((fallen - (25.0 - 70.0 * 0.03)).abs() < 0.001);
        // Zero mobility falls back to the web defaults; huge frames clamp to 0.6.
        let plain = VuPanelConfig {
            mobility_negative: 0.0,
            mobility_positive: 0.0,
            ..config
        };
        assert!((step_angle(0.0, 10.0, &plain, 1.0) - 0.8).abs() < 0.001);
        assert!((step_angle(0.0, 10.0, &plain, 100.0) - 6.0).abs() < 0.001);
        // Tiny frames clamp the factor to at least 0.01.
        assert!((step_angle(0.0, 10.0, &plain, 0.001) - 0.1).abs() < 0.001);
    }

    #[test]
    fn needle_rotation_places_pixels_clockwise_and_caps_the_size() {
        // Single opaque pixel right of the pivot; +90° clockwise moves it below.
        let mut source = Pixmap::new(9, 9).expect("pixmap");
        let white = resvg::tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap();
        *source.pixels_mut().get_mut(5 * 9 + 6).unwrap() = white;
        let (width, height, bgra) = rotate_needle_bgra(&source, 90.0, 4.5, 4.5).expect("rotate");
        assert_eq!((width, height), (9, 9));
        let alpha_at = |x: usize, y: usize| bgra[(y * 9 + x) * 4 + 3];
        // Source pixel (6,5) center (6.5,5.5) around pivot (4.5,4.5) is
        // (+2,+1); +90° clockwise moves it to (-1,+2) = pixel (3,6).
        let mut best = (0usize, 0usize, 0u8);
        for y in 0..9 {
            for x in 0..9 {
                let alpha = alpha_at(x, y);
                if alpha > best.2 {
                    best = (x, y, alpha);
                }
            }
        }
        assert_eq!((best.0, best.1), (3, 6));
        assert!(best.2 > 0);
        // BGRA byte order: white stays white after unpremultiplying.
        let index = (6 * 9 + 3) * 4;
        assert!(bgra[index] > 200 && bgra[index + 1] > 200 && bgra[index + 2] > 200);
        assert_eq!(bgra[index + 3], best.2);

        // Large needles are downscaled to NEEDLE_MAX_DIMENSION on the long side.
        let big = Pixmap::new(900, 570).expect("big pixmap");
        let (width, height, bytes) = rotate_needle_bgra(&big, 30.0, 467.0, 550.0).unwrap();
        assert_eq!(width, NEEDLE_MAX_DIMENSION as u32);
        assert_eq!(
            height,
            (570.0 * NEEDLE_MAX_DIMENSION / 900.0).round() as u32
        );
        assert_eq!(bytes.len(), width as usize * height as usize * 4);
    }

    #[test]
    fn runtime_loads_stub_skins_and_animates_needles_with_playing_state() {
        let now = Instant::now();
        let mut runtime =
            AnalogVuRuntime::from_response("vumeter".to_string(), stub_response()).expect("load");
        assert_eq!(runtime.plugin_id, "vumeter");
        assert_eq!(runtime.active_skin, "stub");
        assert_eq!(runtime.background_size, Some((1280, 800)));
        assert!(!runtime.single);
        assert!(runtime.right.is_some());
        assert_eq!(runtime.left.angle, -45.0);

        // At rest the needle stays at the minimum angle (no repaint needed).
        assert!(!runtime.tick(None, false, now + Duration::from_millis(33)));
        assert_eq!(runtime.left.angle, -45.0);

        // Playing with a full-scale level drives the needle up and swaps the
        // rasterized needle image once the angle bucket changes.
        let before_image = runtime.left.needle.clone();
        let mut changed = false;
        let mut time = now + Duration::from_millis(100);
        for _ in 0..4 {
            changed |= runtime.tick(Some([1.0, 1.0]), true, time);
            time += Duration::from_millis(60);
        }
        assert!(changed);
        assert!(runtime.left.angle > -45.0);
        assert!(runtime.left.angle <= 25.0);
        assert!(!Arc::ptr_eq(&before_image, &runtime.left.needle));
        let rising = runtime.left.angle;
        // More ticks converge toward the zero-level angle (25° for 0 dB).
        for _ in 0..80 {
            runtime.tick(Some([1.0, 1.0]), true, time);
            time += Duration::from_millis(60);
        }
        assert!(runtime.left.angle > rising);
        assert!(
            (runtime.left.angle - 25.0).abs() < 0.5,
            "{}",
            runtime.left.angle
        );
        // Paused / stopped: needles fall back toward the minimum angle.
        for _ in 0..40 {
            runtime.tick(Some([1.0, 1.0]), false, time);
            time += Duration::from_millis(60);
        }
        assert!(runtime.left.angle < rising);
        assert!(runtime.right.as_ref().unwrap().angle < rising);

        // Single-panel bundle loads without a right panel.
        let single = VuMeterSkinBundle {
            single: true,
            right: None,
            ..stub_bundle(true)
        };
        let runtime = AnalogVuRuntime::from_bundle(
            "vumeter".to_string(),
            "stub".to_string(),
            Vec::new(),
            single,
            now,
        )
        .expect("single");
        assert!(runtime.single);
        assert!(runtime.right.is_none());
    }

    fn runtime_error(result: Result<AnalogVuRuntime, String>) -> String {
        match result {
            Ok(_) => panic!("expected VU skin loading to fail"),
            Err(error) => error,
        }
    }

    #[test]
    fn runtime_rejects_corrupt_skin_layers() {
        let mut response = stub_response();
        response.bundle.left.needle = "data:image/png;base64,AAAA".to_string();
        let error = runtime_error(AnalogVuRuntime::from_response(
            "vumeter".to_string(),
            response,
        ));
        assert!(error.contains("needle"), "{error}");
        let mut response = stub_response();
        response.bundle.background = Some("not-a-data-url".to_string());
        let error = runtime_error(AnalogVuRuntime::from_response(
            "vumeter".to_string(),
            response,
        ));
        assert!(error.contains("background"), "{error}");
    }
}
