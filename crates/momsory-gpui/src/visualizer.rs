//! Native visualizer plugin host.
//!
//! The web build runs visualizer plugins inside a dedicated Web Worker: the
//! worker calls `onFrame(data)` and returns a list of canvas draw commands
//! which the main thread replays on a 2D canvas. The native GPUI build has no
//! WebView, so this module hosts the same plugin contract natively:
//!
//! * [`VisualizerHost`] evaluates the plugin source in Boa (a pure-Rust JS
//!   engine, no C toolchain, no browser) with tight loop/recursion/stack limits
//!   and a no-op `console`, then calls `JSON.stringify(onFrame(data))` once per
//!   frame. The plugin's return value never touches the host outside the JSON
//!   string, which is parsed into a bounded [`VisualizerCommand`] list.
//! * [`paint_visualizer`] replays those commands with GPUI painting primitives
//!   (quads, paths, shaped text) inside the rect of the skin's `Spectrum`
//!   element, so activating a visualizer plugin in the Plugin Market replaces
//!   the built-in spectrum bars with the plugin output (and falls back to the
//!   built-in bars when the plugin fails to load or throws).
//!
//! Supported commands match `src/components/VisualizerCanvas.svelte`:
//! `rect`, `vgradient`, `circle`, `ring`, `line`, `polyline`, `text`.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use boa_engine::{Context, Source};
use gpui_kit::*;
use serde_json::Value;

use crate::skin_render::{lerp_color, parse_css_color};

/// Maximum number of draw commands executed per frame (same as the web host).
pub const MAX_COMMANDS: usize = 512;
/// Maximum number of coordinate pairs in a `polyline` command.
pub const MAX_POLYLINE_POINTS: usize = 64;
/// Maximum number of characters painted by a `text` command.
pub const MAX_TEXT_CHARS: usize = 200;
/// Loop iterations allowed per JS call frame and frame evaluation.
pub const LOOP_ITERATION_LIMIT: u64 = 1_000_000;
/// JS recursion limit for plugin code.
pub const RECURSION_LIMIT: usize = 64;
/// JS value stack limit for plugin code (bytes).
pub const STACK_SIZE_LIMIT: usize = 256 * 1024;
/// Reference size the plugin draws against (the skin `Spectrum` host size).
pub const DESIGN_WIDTH: f32 = 200.0;
pub const DESIGN_HEIGHT: f32 = 78.0;
/// How long [`VisualizerWorker::start`] waits for the plugin script to load.
pub const WORKER_INIT_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a single `onFrame` call may take before the host abandons the
/// worker and falls back to the built-in spectrum bars.
pub const WORKER_FRAME_TIMEOUT: Duration = Duration::from_millis(1200);

/// One parsed draw command returned by a visualizer plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum VisualizerCommand {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        fill: String,
        radius: f32,
    },
    VGradient {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        top: String,
        bottom: String,
        radius: f32,
    },
    Circle {
        x: f32,
        y: f32,
        radius: f32,
        fill: String,
    },
    Ring {
        x: f32,
        y: f32,
        radius: f32,
        stroke: String,
        line_width: f32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: String,
        line_width: f32,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        stroke: String,
        line_width: f32,
    },
    Text {
        text: String,
        x: f32,
        y: f32,
        font: String,
        fill: String,
        align: TextCommandAlign,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextCommandAlign {
    Left,
    Center,
    Right,
}

/// Per-frame input handed to the plugin's `onFrame(data)`.
#[derive(Clone, Debug)]
pub struct VisualizerFrame {
    pub bars: [f32; 32],
    pub width: f32,
    pub height: f32,
    pub dpr: f32,
    pub playing: bool,
    pub time: f64,
}

impl VisualizerFrame {
    /// Serializes the frame data as the JS object literal passed to `onFrame`.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(320);
        out.push_str("{\"bars\":[");
        for (index, value) in self.bars.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let value = if value.is_finite() { *value } else { 0.0 };
            out.push_str(&format!("{value:.5}"));
        }
        let time = if self.time.is_finite() {
            self.time
        } else {
            0.0
        };
        out.push_str(&format!(
            "],\"width\":{:.2},\"height\":{:.2},\"dpr\":{:.2},\"playing\":{},\"time\":{time:.4}}}",
            self.width, self.height, self.dpr, self.playing
        ));
        out
    }
}

/// A Boa-backed visualizer plugin instance.
pub struct VisualizerHost {
    context: Context,
}

impl VisualizerHost {
    /// Creates a fresh JS context, installs a no-op `console`, evaluates the
    /// plugin source, and verifies that it defined `onFrame`.
    pub fn new(script: &str) -> Result<Self, String> {
        let mut context = Context::default();
        {
            let limits = context.runtime_limits_mut();
            limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
            limits.set_recursion_limit(RECURSION_LIMIT);
            limits.set_stack_size_limit(STACK_SIZE_LIMIT);
        }
        // Web Workers have a console; give plugins the same no-op surface so
        // debug logging never fails the sandboxed host.
        let shim = "var console = { log: function(){}, info: function(){}, warn: function(){}, error: function(){}, debug: function(){} };";
        context
            .eval(Source::from_bytes(shim))
            .map_err(|error| format!("visualizer shim error: {error}"))?;
        context
            .eval(Source::from_bytes(script.as_bytes()))
            .map_err(|error| format!("visualizer script error: {error}"))?;
        let kind = context
            .eval(Source::from_bytes("typeof onFrame"))
            .map_err(|error| format!("visualizer script error: {error}"))?;
        let is_function = kind
            .as_string()
            .map(|text| text.to_std_string_escaped() == "function")
            .unwrap_or(false);
        if !is_function {
            return Err("visualizer script must define onFrame(data)".to_string());
        }
        Ok(Self { context })
    }

    /// Runs `onFrame(data)` in the plugin context and parses its command list.
    pub fn frame(&mut self, frame: &VisualizerFrame) -> Result<Vec<VisualizerCommand>, String> {
        let code = format!(
            "JSON.stringify(typeof onFrame === 'function' ? onFrame({}) : [])",
            frame.to_json()
        );
        let value = self
            .context
            .eval(Source::from_bytes(code.as_bytes()))
            .map_err(|error| format!("onFrame failed: {error}"))?;
        let Some(text) = value.as_string().map(|text| text.to_std_string_escaped()) else {
            return Err("onFrame must return an array of commands".to_string());
        };
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|error| format!("onFrame returned non-JSON commands: {error}"))?;
        Ok(parse_commands(&parsed))
    }
}

/// Off-UI-thread plugin executor: a dedicated `momsory-visualizer` thread owns
/// the Boa context and evaluates `onFrame` for each frame sent to it, mirroring
/// the web build's Web Worker. The GPUI tick keeps at most one frame in flight
/// and enforces [`WORKER_FRAME_TIMEOUT`], so a plugin that hangs only costs
/// its own worker thread (which is abandoned) and the built-in bars return.
pub struct VisualizerWorker {
    frame_tx: Option<Sender<VisualizerFrame>>,
    result_rx: Receiver<Result<Vec<VisualizerCommand>, String>>,
}

impl VisualizerWorker {
    /// Spawns the worker thread, evaluates `script` there and waits up to
    /// [`WORKER_INIT_TIMEOUT`] for it to define `onFrame`.
    pub fn start(script: String) -> Result<Self, String> {
        Self::start_with_timeout(script, WORKER_INIT_TIMEOUT)
    }

    /// Same as [`VisualizerWorker::start`] with an explicit init timeout.
    pub fn start_with_timeout(script: String, init_timeout: Duration) -> Result<Self, String> {
        let (frame_tx, frame_rx) = mpsc::channel::<VisualizerFrame>();
        let (result_tx, result_rx) = mpsc::channel::<Result<Vec<VisualizerCommand>, String>>();
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("momsory-visualizer".to_string())
            .spawn(move || {
                let mut host = match VisualizerHost::new(&script) {
                    Ok(host) => {
                        let _ = init_tx.send(Ok(()));
                        host
                    }
                    Err(error) => {
                        let _ = init_tx.send(Err(error));
                        return;
                    }
                };
                while let Ok(frame) = frame_rx.recv() {
                    if result_tx.send(host.frame(&frame)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| format!("visualizer worker thread: {error}"))?;
        match init_rx.recv_timeout(init_timeout) {
            Ok(Ok(())) => Ok(Self {
                frame_tx: Some(frame_tx),
                result_rx,
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("visualizer plugin load timed out".to_string()),
        }
    }

    /// Queues one frame (the caller keeps at most one frame in flight). Returns
    /// false when the worker thread is no longer running.
    pub fn send_frame(&mut self, frame: VisualizerFrame) -> bool {
        let Some(tx) = self.frame_tx.as_ref() else {
            return false;
        };
        tx.send(frame).is_ok()
    }

    /// Non-blocking poll for the in-flight frame result.
    pub fn poll(&mut self) -> Option<Result<Vec<VisualizerCommand>, String>> {
        match self.result_rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("visualizer worker stopped".to_string())),
        }
    }
}

impl Drop for VisualizerWorker {
    fn drop(&mut self) {
        // Closing the frame channel lets the worker thread exit after the
        // frame it is currently evaluating (if any).
        self.frame_tx.take();
    }
}

fn finite(value: Option<&Value>, fallback: f32) -> f32 {
    match value {
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| value as f32)
            .unwrap_or(fallback),
        _ => fallback,
    }
}

fn color_text(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        _ => fallback.to_string(),
    }
}

fn text_arg(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(MAX_TEXT_CHARS)
            .collect(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// Parses the JSON command array returned by `onFrame` with the same limits
/// and defaults as the web host (`VisualizerCanvas.svelte`).
pub fn parse_commands(value: &Value) -> Vec<VisualizerCommand> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut commands = Vec::new();
    for item in items.iter().take(MAX_COMMANDS) {
        let Some(command) = item.as_array() else {
            continue;
        };
        let Some(op) = command.first().and_then(Value::as_str) else {
            continue;
        };
        match op {
            "rect" | "vgradient" => {
                let x = finite(command.get(1), 0.0);
                let y = finite(command.get(2), 0.0);
                let width = finite(command.get(3), 0.0);
                let height = finite(command.get(4), 0.0);
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                let radius_index = if op == "rect" { 6 } else { 7 };
                let radius = finite(command.get(radius_index), 0.0)
                    .max(0.0)
                    .min(width.min(height) / 2.0);
                if op == "rect" {
                    commands.push(VisualizerCommand::Rect {
                        x,
                        y,
                        width,
                        height,
                        fill: color_text(command.get(5), "#ffffff"),
                        radius,
                    });
                } else {
                    commands.push(VisualizerCommand::VGradient {
                        x,
                        y,
                        width,
                        height,
                        top: color_text(command.get(5), "#ffffff"),
                        bottom: color_text(command.get(6), "#000000"),
                        radius,
                    });
                }
            }
            "circle" => commands.push(VisualizerCommand::Circle {
                x: finite(command.get(1), 0.0),
                y: finite(command.get(2), 0.0),
                radius: finite(command.get(3), 0.0).max(0.0),
                fill: color_text(command.get(4), "#ffffff"),
            }),
            "ring" => commands.push(VisualizerCommand::Ring {
                x: finite(command.get(1), 0.0),
                y: finite(command.get(2), 0.0),
                radius: finite(command.get(3), 0.0).max(0.0),
                stroke: color_text(command.get(4), "#ffffff"),
                line_width: finite(command.get(5), 1.0).max(0.1),
            }),
            "line" => commands.push(VisualizerCommand::Line {
                x1: finite(command.get(1), 0.0),
                y1: finite(command.get(2), 0.0),
                x2: finite(command.get(3), 0.0),
                y2: finite(command.get(4), 0.0),
                stroke: color_text(command.get(5), "#ffffff"),
                line_width: finite(command.get(6), 1.0).max(0.1),
            }),
            "polyline" => {
                let Some(points) = command.get(1).and_then(Value::as_array) else {
                    continue;
                };
                if points.len() < 4 {
                    continue;
                }
                let mut parsed = Vec::new();
                let mut index = 0;
                while index + 1 < points.len() && parsed.len() < MAX_POLYLINE_POINTS {
                    parsed.push([
                        finite(points.get(index), 0.0),
                        finite(points.get(index + 1), 0.0),
                    ]);
                    index += 2;
                }
                if parsed.len() < 2 {
                    continue;
                }
                commands.push(VisualizerCommand::Polyline {
                    points: parsed,
                    stroke: color_text(command.get(2), "#ffffff"),
                    line_width: finite(command.get(3), 1.0).max(0.1),
                });
            }
            "text" => {
                let text = text_arg(command.get(1));
                if text.is_empty() {
                    continue;
                }
                let align = match command.get(6).and_then(Value::as_str) {
                    Some("center") => TextCommandAlign::Center,
                    Some("right") => TextCommandAlign::Right,
                    _ => TextCommandAlign::Left,
                };
                commands.push(VisualizerCommand::Text {
                    text,
                    x: finite(command.get(2), 0.0),
                    y: finite(command.get(3), 0.0),
                    font: color_text(command.get(4), "12px sans-serif"),
                    fill: color_text(command.get(5), "#ffffff"),
                    align,
                });
            }
            _ => {}
        }
    }
    commands
}

fn css_color(value: &str, fallback: Hsla) -> Hsla {
    if let Some(color) = parse_css_color(value) {
        return color;
    }
    let named = match value.trim().to_ascii_lowercase().as_str() {
        "transparent" => Some(hsla(0.0, 0.0, 0.0, 0.0)),
        "white" => Some(hsla(0.0, 0.0, 1.0, 1.0)),
        "black" => Some(hsla(0.0, 0.0, 0.0, 1.0)),
        "red" => Some(hsla(0.0, 1.0, 0.5, 1.0)),
        "green" => Some(hsla(120.0 / 360.0, 1.0, 0.25, 1.0)),
        "blue" => Some(hsla(240.0 / 360.0, 1.0, 0.5, 1.0)),
        "orange" => Some(hsla(39.0 / 360.0, 1.0, 0.5, 1.0)),
        "yellow" => Some(hsla(60.0 / 360.0, 1.0, 0.5, 1.0)),
        "cyan" | "aqua" => Some(hsla(180.0 / 360.0, 1.0, 0.5, 1.0)),
        "magenta" | "fuchsia" => Some(hsla(300.0 / 360.0, 1.0, 0.5, 1.0)),
        "gray" | "grey" => Some(hsla(0.0, 0.0, 0.5, 1.0)),
        _ => None,
    };
    named.unwrap_or(fallback)
}

fn circle_points(cx: f32, cy: f32, radius: f32, segments: usize) -> Vec<Point<Pixels>> {
    let segments = segments.max(8);
    (0..segments)
        .map(|index| {
            let angle = index as f32 / segments as f32 * std::f32::consts::TAU;
            point(px(cx + angle.cos() * radius), px(cy + angle.sin() * radius))
        })
        .collect()
}

fn parse_font_spec(spec: &str) -> (f32, bool, String) {
    let mut size = 12.0_f32;
    let mut bold = false;
    let mut family_tokens: Vec<&str> = Vec::new();
    let mut seen_size = false;
    for token in spec.split_whitespace() {
        if !seen_size {
            if let Some(raw) = token
                .strip_suffix("px")
                .or_else(|| token.strip_suffix("PX"))
            {
                if let Ok(parsed) = raw.parse::<f32>() {
                    if parsed.is_finite() && parsed > 0.0 {
                        size = parsed.clamp(4.0, 96.0);
                        seen_size = true;
                        continue;
                    }
                }
            }
            let lower = token.to_ascii_lowercase();
            if lower == "bold" || lower == "bolder" {
                bold = true;
                continue;
            }
            if lower == "italic" || lower == "oblique" || lower == "normal" {
                continue;
            }
            if let Ok(weight) = lower.parse::<u32>() {
                if weight >= 600 {
                    bold = true;
                }
                continue;
            }
        }
        family_tokens.push(token);
    }
    // Canvas font lists can name several fallback families; GPUI takes one.
    let joined = family_tokens.join(" ");
    let first = joined
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .trim();
    let family = if first.is_empty() {
        "sans-serif".to_string()
    } else {
        first.to_string()
    };
    (size, bold, family)
}

/// Replays plugin draw commands inside `bounds`, scaling from the design size
/// (`DESIGN_WIDTH` × `DESIGN_HEIGHT`) to the host rect.
pub fn paint_visualizer(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    commands: &[VisualizerCommand],
    design_size: [f32; 2],
    fallback: Hsla,
) {
    let origin_x = bounds.origin.x.as_f32();
    let origin_y = bounds.origin.y.as_f32();
    let sx = bounds.size.width.as_f32() / design_size[0].max(1.0);
    let sy = bounds.size.height.as_f32() / design_size[1].max(1.0);
    let map_x = |x: f32| origin_x + x * sx;
    let map_y = |y: f32| origin_y + y * sy;

    for command in commands.iter().take(MAX_COMMANDS) {
        match command {
            VisualizerCommand::Rect {
                x,
                y,
                width,
                height,
                fill: fill_color,
                radius,
            } => {
                let x0 = map_x(*x);
                let y0 = map_y(*y);
                let w = (*width * sx).max(0.0);
                let h = (*height * sy).max(0.0);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let radius = (*radius * sx.min(sy)).max(0.0).min(w.min(h) / 2.0);
                let quad = fill(
                    Bounds {
                        origin: point(px(x0), px(y0)),
                        size: size(px(w), px(h)),
                    },
                    css_color(fill_color, fallback),
                )
                .corner_radii(Corners::all(px(radius)));
                window.paint_quad(quad);
            }
            VisualizerCommand::VGradient {
                x,
                y,
                width,
                height,
                top,
                bottom,
                radius,
            } => {
                let x0 = map_x(*x);
                let y0 = map_y(*y);
                let w = (*width * sx).max(0.0);
                let h = (*height * sy).max(0.0);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let radius = (*radius * sx.min(sy)).max(0.0).min(w.min(h) / 2.0);
                let top_color = css_color(top, fallback);
                let bottom_color = css_color(bottom, fallback);
                // GPUI quads are solid fills, so approximate the vertical
                // gradient with horizontal bands (outer bands keep the radius).
                const BANDS: usize = 16;
                let band_h = h / BANDS as f32;
                for band in 0..BANDS {
                    let amount = (band as f32 + 0.5) / BANDS as f32;
                    let color = lerp_color(top_color, bottom_color, amount);
                    let top_round = if band == 0 { radius } else { 0.0 };
                    let bottom_round = if band == BANDS - 1 { radius } else { 0.0 };
                    let quad = fill(
                        Bounds {
                            origin: point(px(x0), px(y0 + band as f32 * band_h)),
                            size: size(px(w), px(band_h + 0.5)),
                        },
                        color,
                    )
                    .corner_radii(Corners {
                        top_left: px(top_round),
                        top_right: px(top_round),
                        bottom_right: px(bottom_round),
                        bottom_left: px(bottom_round),
                    });
                    window.paint_quad(quad);
                }
            }
            VisualizerCommand::Circle { x, y, radius, fill } => {
                if *radius <= 0.0 {
                    continue;
                }
                let points = circle_points(map_x(*x), map_y(*y), *radius * sx.min(sy), 40);
                let mut builder = PathBuilder::fill();
                builder.add_polygon(&points, true);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(fill, fallback));
                }
            }
            VisualizerCommand::Ring {
                x,
                y,
                radius,
                stroke,
                line_width,
            } => {
                if *radius <= 0.0 {
                    continue;
                }
                let points = circle_points(map_x(*x), map_y(*y), *radius * sx.min(sy), 40);
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                builder.add_polygon(&points, true);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Line {
                x1,
                y1,
                x2,
                y2,
                stroke,
                line_width,
            } => {
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                builder.move_to(point(px(map_x(*x1)), px(map_y(*y1))));
                builder.line_to(point(px(map_x(*x2)), px(map_y(*y2))));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Polyline {
                points,
                stroke,
                line_width,
            } => {
                if points.len() < 2 {
                    continue;
                }
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                for (index, [x, y]) in points.iter().enumerate() {
                    let target = point(px(map_x(*x)), px(map_y(*y)));
                    if index == 0 {
                        builder.move_to(target);
                    } else {
                        builder.line_to(target);
                    }
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Text {
                text,
                x,
                y,
                font,
                fill,
                align,
            } => {
                let (font_size, bold, family) = parse_font_spec(font);
                let scaled_size = (font_size * sy).clamp(4.0, 96.0);
                let base_font = window.text_style().font();
                let mut text_font = base_font;
                text_font.family = family.into();
                if bold {
                    text_font.weight = FontWeight::BOLD;
                }
                let color = css_color(fill, fallback);
                let run = TextRun {
                    len: text.len(),
                    font: text_font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    px(scaled_size),
                    &[run],
                    None,
                );
                let width = line.width().as_f32();
                let aligned_x = match align {
                    TextCommandAlign::Left => map_x(*x),
                    TextCommandAlign::Center => map_x(*x) - width / 2.0,
                    TextCommandAlign::Right => map_x(*x) - width,
                };
                // Canvas fillText uses the baseline as `y`; shaped lines are
                // painted from the top-left, so lift by the ascent estimate.
                let aligned_y = map_y(*y) - scaled_size * 0.8;
                let _ = line.paint(
                    point(px(aligned_x), px(aligned_y)),
                    px(scaled_size),
                    gpui_kit::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DESIGN_HEIGHT, DESIGN_WIDTH, MAX_COMMANDS, MAX_POLYLINE_POINTS, MAX_TEXT_CHARS,
        TextCommandAlign, VisualizerCommand, VisualizerFrame, VisualizerHost, VisualizerWorker,
        css_color, parse_commands, parse_font_spec,
    };
    use crate::skin_render::parse_css_color;
    use gpui_kit::hsla;
    use serde_json::{Value, json};

    #[test]
    fn frame_json_has_all_plugin_fields() {
        let frame = VisualizerFrame {
            bars: [0.25; 32],
            width: 200.0,
            height: 78.0,
            dpr: 1.0,
            playing: true,
            time: 1.5,
        };
        let json = frame.to_json();
        assert!(json.contains("\"bars\":[0.25000,0.25000"));
        assert!(json.contains("\"width\":200.00"));
        assert!(json.contains("\"height\":78.00"));
        assert!(json.contains("\"dpr\":1.00"));
        assert!(json.contains("\"playing\":true"));
        assert!(json.contains("\"time\":1.5000"));
    }

    #[test]
    fn parse_commands_matches_web_host_defaults_and_limits() {
        let value = json!([
            ["rect", 1, 2, 10, 20, "#ff0000", 99],
            ["rect", 0, 0, 0, 20, "#ff0000"],
            ["vgradient", 0, 0, 10, 10, "#111111", "#222222", 4],
            ["circle", 5, 6, -3, "rgba(1,2,3,0.5)"],
            ["ring", 5, 6, 7, "orange", 0],
            ["line", 0, 0, 10, 10, "#fff", 2],
            ["polyline", [0, 0, 1, 1, 2, 2], "#fff", 1.5],
            ["polyline", [0, 0], "#fff", 1.5],
            [
                "text",
                "hi\u{0007}there",
                10,
                20,
                "bold 14px Inter",
                "#fff",
                "center"
            ],
            ["text", "", 0, 0, "12px sans-serif", "#fff"],
            ["unknown", 1, 2, 3],
            "not-an-array",
            [42],
        ]);
        let commands = parse_commands(&value);
        assert_eq!(commands.len(), 7);
        assert_eq!(
            commands[0],
            VisualizerCommand::Rect {
                x: 1.0,
                y: 2.0,
                width: 10.0,
                height: 20.0,
                fill: "#ff0000".into(),
                radius: 5.0,
            }
        );
        assert!(
            matches!(commands[1], VisualizerCommand::VGradient { radius, .. } if radius == 4.0)
        );
        assert!(matches!(commands[2], VisualizerCommand::Circle { radius, .. } if radius == 0.0));
        assert!(
            matches!(&commands[3], VisualizerCommand::Ring { stroke, line_width, .. } if stroke == "orange" && *line_width == 0.1)
        );
        assert!(
            matches!(commands[4], VisualizerCommand::Line { line_width, .. } if line_width == 2.0)
        );
        match &commands[5] {
            VisualizerCommand::Polyline { points, .. } => {
                assert_eq!(points, &vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]);
            }
            other => panic!("expected polyline, got {other:?}"),
        }
        match &commands[6] {
            VisualizerCommand::Text {
                text, font, align, ..
            } => {
                assert_eq!(text, "hi there");
                assert_eq!(font, "bold 14px Inter");
                assert_eq!(*align, TextCommandAlign::Center);
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn parse_commands_ignores_non_arrays_and_caps_command_count() {
        assert!(parse_commands(&json!({"not": "an array"})).is_empty());
        let many: Vec<Value> = (0..(MAX_COMMANDS + 40))
            .map(|index| json!(["circle", index, 0, 1, "#fff"]))
            .collect();
        assert_eq!(parse_commands(&Value::Array(many)).len(), MAX_COMMANDS);
        let long_text = "x".repeat(MAX_TEXT_CHARS + 50);
        let commands = parse_commands(&json!([["text", long_text, 0, 0]]));
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => {
                assert_eq!(text.chars().count(), MAX_TEXT_CHARS)
            }
            other => panic!("expected text, got {other:?}"),
        }
        let long_polyline: Vec<f32> = (0..(MAX_POLYLINE_POINTS * 4))
            .map(|value| value as f32)
            .collect();
        let commands = parse_commands(&json!([["polyline", long_polyline, "#fff", 1]]));
        match &commands[0] {
            VisualizerCommand::Polyline { points, .. } => {
                assert_eq!(points.len(), MAX_POLYLINE_POINTS);
            }
            other => panic!("expected polyline, got {other:?}"),
        }
    }

    #[test]
    fn font_spec_parser_reads_size_weight_and_family() {
        assert_eq!(
            parse_font_spec("bold 14px Inter"),
            (14.0, true, "Inter".to_string())
        );
        assert_eq!(
            parse_font_spec("12px \"Segoe UI\", sans-serif"),
            (12.0, false, "Segoe UI".to_string())
        );
        assert_eq!(
            parse_font_spec("600 9px sans-serif"),
            (9.0, true, "sans-serif".to_string())
        );
        assert_eq!(parse_font_spec(""), (12.0, false, "sans-serif".to_string()));
    }

    #[test]
    fn host_runs_example_visualizer_plugin() {
        let script = include_str!("../../../plugins/example-visualizer/visualizer.js");
        let mut host = VisualizerHost::new(script).expect("example plugin loads");
        let mut frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        };
        frame.bars[0..6].fill(0.8);
        frame.bars[16..32].fill(0.4);
        let commands = host.frame(&frame).expect("frame renders");
        assert_eq!(commands.len(), 6);
        assert!(matches!(
            &commands[0],
            VisualizerCommand::Ring { x, y, radius, stroke, line_width }
                if (*x - 100.0).abs() < 1e-3
                    && (*y - 39.0).abs() < 1e-3
                    && *radius > 24.0
                    && stroke == "rgba(255,164,43,0.9)"
                    && *line_width == 2.5
        ));
        assert!(matches!(&commands[2], VisualizerCommand::Circle { radius, .. } if *radius > 5.0));
        assert!(matches!(&commands[3], VisualizerCommand::Circle { .. }));
    }

    #[test]
    fn host_reports_script_and_runtime_errors_and_restricts_loops() {
        assert!(VisualizerHost::new("var x = 1;").is_err());
        assert!(VisualizerHost::new("function onFrame( {").is_err());

        let mut throwing = VisualizerHost::new("function onFrame() { throw new Error('boom'); }")
            .expect("plugin loads");
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: false,
            time: 0.0,
        };
        let error = throwing.frame(&frame).unwrap_err();
        assert!(error.contains("boom"), "unexpected error: {error}");

        let mut looping =
            VisualizerHost::new("function onFrame() { while (true) {} }").expect("plugin loads");
        assert!(looping.frame(&frame).is_err());

        let mut bad_return = VisualizerHost::new("function onFrame() { return function() {}; }")
            .expect("plugin loads");
        assert!(bad_return.frame(&frame).is_err());

        let mut empty =
            VisualizerHost::new("function onFrame() { return 7; }").expect("plugin loads");
        assert!(empty.frame(&frame).unwrap().is_empty());

        let mut console_ok = VisualizerHost::new(
            "console.log('x'); function onFrame() { console.warn('y'); return [['circle', 1, 2, 3, '#fff']]; }",
        )
        .expect("console shim works");
        assert_eq!(console_ok.frame(&frame).unwrap().len(), 1);
    }

    fn wait_worker(
        worker: &mut VisualizerWorker,
        timeout: std::time::Duration,
    ) -> Option<Result<Vec<VisualizerCommand>, String>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(result) = worker.poll() {
                return Some(result);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    #[test]
    fn worker_thread_evaluates_plugin_frames_and_reports_errors() {
        let frame = VisualizerFrame {
            bars: [0.5; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.25,
        };
        let script = include_str!("../../../plugins/example-visualizer/visualizer.js");
        let mut worker = VisualizerWorker::start(script.to_string()).expect("worker starts");
        assert!(worker.poll().is_none());
        assert!(worker.send_frame(frame.clone()));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("frame result arrives")
            .expect("frame renders");
        assert_eq!(commands.len(), 6);
        // A second frame reuses the same worker/context.
        assert!(worker.send_frame(frame.clone()));
        let second = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("second frame")
            .expect("second frame renders");
        assert_eq!(second.len(), 6);
        drop(worker);

        // Scripts that fail to load never reach the worker loop.
        assert!(VisualizerWorker::start("var x = 1;".to_string()).is_err());
        assert!(VisualizerWorker::start("function onFrame( {".to_string()).is_err());

        // Throws inside onFrame surface as frame errors, not init errors.
        let mut throwing =
            VisualizerWorker::start("function onFrame() { throw new Error('boom'); }".to_string())
                .expect("throwing plugin starts");
        assert!(throwing.send_frame(frame.clone()));
        let error = wait_worker(&mut throwing, std::time::Duration::from_secs(2))
            .expect("error result")
            .unwrap_err();
        assert!(error.contains("boom"), "unexpected error: {error}");

        // Infinite loops are stopped by Boa's per-call loop limit.
        let mut looping =
            VisualizerWorker::start("function onFrame() { while (true) {} }".to_string())
                .expect("looping plugin starts");
        assert!(looping.send_frame(frame.clone()));
        assert!(
            wait_worker(&mut looping, std::time::Duration::from_secs(2))
                .expect("loop error result")
                .is_err()
        );

        // A top-level infinite loop is stopped by the loop limit at load time.
        assert!(VisualizerWorker::start("while (true) {}".to_string()).is_err());

        // A slow script that exceeds the init timeout is abandoned instead of
        // blocking the caller; the worker thread finishes on its own.
        let slow = "let acc = 0; for (let i = 0; i < 999999; i++) { acc += Math.sin(i); } function onFrame() { return []; }";
        let start = std::time::Instant::now();
        let timed_out = VisualizerWorker::start_with_timeout(
            slow.to_string(),
            std::time::Duration::from_millis(1),
        );
        match timed_out {
            Err(error) => assert!(error.contains("timed out"), "unexpected error: {error}"),
            Ok(_) => panic!("slow script should exceed a 1 ms init timeout"),
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn named_css_colors_are_supported() {
        assert_eq!(css_color("transparent", hsla(0.0, 0.0, 0.0, 1.0)).a, 0.0);
        assert_eq!(css_color("white", hsla(0.0, 0.0, 0.5, 1.0)).l, 1.0);
        let fallback = hsla(0.5, 0.5, 0.5, 1.0);
        assert_eq!(css_color("not-a-color", fallback), fallback);
        assert!(parse_css_color("rgba(255,164,43,0.9)").is_some());
    }
}
