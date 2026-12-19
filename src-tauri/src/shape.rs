//! Native non-rectangular window region support (Windows `SetWindowRgn`).
//!
//! The renderer masks the WebView visually with the same shape; this module
//! clips the actual Win32 window region so transparent outside pixels neither
//! render nor intercept mouse clicks. Region specs are normalized so they can
//! be re-applied on every resize / DPI change without involving the frontend.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::Manager;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WindowShapeSpec {
    Ellipse,
    RoundedRect {
        radius: f64,
    },
    Polygon {
        points: Vec<[f64; 2]>,
    },
    Mask {
        rows: u32,
        /// `[rowIndex, normalizedX0, normalizedX1]` scanline runs.
        spans: Vec<(u32, f32, f32)>,
    },
}

#[derive(Default)]
pub struct WindowShapeState(pub Mutex<Option<WindowShapeSpec>>);

/// Applies the shape to the calling WebView window and remembers it so resize
/// and DPI events can rebuild the native region.
#[tauri::command]
pub fn set_window_shape(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, WindowShapeState>,
    shape: Option<WindowShapeSpec>,
) -> Result<(), String> {
    apply_webview(&window, shape.as_ref())?;
    let mut guard = state
        .0
        .lock()
        .map_err(|_| "창 모양 상태를 잠그지 못했습니다.".to_string())?;
    *guard = shape;
    Ok(())
}

/// Re-applies the stored region after the main window changes size or DPI.
pub fn reapply_for_window(window: &tauri::Window) {
    let Some(state) = window.app_handle().try_state::<WindowShapeState>() else {
        return;
    };
    let spec = state.0.lock().ok().and_then(|guard| guard.clone());
    if let Err(error) = apply_window(window, spec.as_ref()) {
        eprintln!("[shape] 창 영역 재적용 실패: {error}");
    }
}

fn apply_webview(
    window: &tauri::WebviewWindow,
    spec: Option<&WindowShapeSpec>,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let hwnd = window
            .hwnd()
            .map_err(|error| format!("창 핸들을 얻지 못했습니다: {error}"))?;
        let size = window
            .inner_size()
            .map_err(|error| format!("창 크기를 얻지 못했습니다: {error}"))?;
        let scale = window
            .scale_factor()
            .map_err(|error| format!("창 배율을 얻지 못했습니다: {error}"))?;
        native::apply(hwnd.0 as *mut std::ffi::c_void, spec, size.width, size.height, scale)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, spec);
        Ok(())
    }
}

fn apply_window(window: &tauri::Window, spec: Option<&WindowShapeSpec>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let hwnd = window
            .hwnd()
            .map_err(|error| format!("창 핸들을 얻지 못했습니다: {error}"))?;
        let size = window
            .inner_size()
            .map_err(|error| format!("창 크기를 얻지 못했습니다: {error}"))?;
        let scale = window
            .scale_factor()
            .map_err(|error| format!("창 배율을 얻지 못했습니다: {error}"))?;
        native::apply(hwnd.0 as *mut std::ffi::c_void, spec, size.width, size.height, scale)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, spec);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod native {
    use std::ffi::c_void;

    use super::WindowShapeSpec;

    type Hrgn = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RectI {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct PointI {
        x: i32,
        y: i32,
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateEllipticRgn(left: i32, top: i32, right: i32, bottom: i32) -> Hrgn;
        fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            ellipse_width: i32,
            ellipse_height: i32,
        ) -> Hrgn;
        fn CreatePolygonRgn(points: *const PointI, count: i32, fill_mode: i32) -> Hrgn;
        fn ExtCreateRegion(
            transform: *const c_void,
            size: u32,
            region_data: *const c_void,
        ) -> Hrgn;
        fn DeleteObject(object: *mut c_void) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowRgn(hwnd: *mut c_void, region: Hrgn, redraw: i32) -> i32;
    }

    const RDH_RECTANGLES: u32 = 1;
    const RGNDATA_HEADER_SIZE: u32 = 32;
    const WINDING: i32 = 2;

    fn mask_region(rows: u32, width: i32, height: i32, spans: &[(u32, f32, f32)]) -> Option<Hrgn> {
        if rows == 0 || rows > 4096 || spans.is_empty() {
            return None;
        }
        let mut rects: Vec<RectI> = Vec::with_capacity(spans.len());
        for &(row, x0, x1) in spans {
            if row >= rows || !x0.is_finite() || !x1.is_finite() {
                continue;
            }
            let (nx0, nx1) = (x0.clamp(0.0, 1.0), x1.clamp(0.0, 1.0));
            if nx1 <= nx0 {
                continue;
            }
            let px0 = ((nx0 * width as f32).round() as i32).clamp(0, width);
            let mut px1 = ((nx1 * width as f32).round() as i32).clamp(0, width);
            if px1 <= px0 {
                px1 = (px0 + 1).min(width);
            }
            let py0 = ((row as f64 / rows as f64) * height as f64).round() as i32;
            let py1 = (((row + 1) as f64 / rows as f64) * height as f64).round() as i32;
            if py0 < 0 || py1 <= py0 || py0 >= height || px1 <= px0 {
                continue;
            }
            rects.push(RectI {
                left: px0,
                top: py0,
                right: px1,
                bottom: py1.min(height),
            });
        }
        if rects.is_empty() {
            return None;
        }
        // RGNDATAHEADER (8 x u32 = 32 bytes) followed by RGNDATA RECT entries.
        let mut buffer: Vec<u32> = Vec::with_capacity(8 + rects.len() * 4);
        buffer.push(RGNDATA_HEADER_SIZE);
        buffer.push(RDH_RECTANGLES);
        buffer.push(rects.len() as u32);
        buffer.push((rects.len() * 16) as u32);
        buffer.push(0);
        buffer.push(0);
        buffer.push(width as u32);
        buffer.push(height as u32);
        for rect in &rects {
            buffer.push(rect.left as u32);
            buffer.push(rect.top as u32);
            buffer.push(rect.right as u32);
            buffer.push(rect.bottom as u32);
        }
        let size = (buffer.len() * 4) as u32;
        let region = unsafe {
            ExtCreateRegion(
                std::ptr::null(),
                size,
                buffer.as_ptr() as *const c_void,
            )
        };
        if region.is_null() {
            None
        } else {
            Some(region)
        }
    }

    fn build_region(
        spec: &WindowShapeSpec,
        width: i32,
        height: i32,
        scale: f64,
    ) -> Option<Hrgn> {
        match spec {
            WindowShapeSpec::Ellipse => {
                let region = unsafe { CreateEllipticRgn(0, 0, width + 1, height + 1) };
                (!region.is_null()).then_some(region)
            }
            WindowShapeSpec::RoundedRect { radius } => {
                let max_radius = (width.min(height) / 2) as f64;
                let radius = if radius.is_finite() {
                    (radius.max(0.0) * scale).min(max_radius).round() as i32
                } else {
                    0
                };
                let region =
                    unsafe { CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2) };
                (!region.is_null()).then_some(region)
            }
            WindowShapeSpec::Polygon { points } => {
                if points.len() < 3 {
                    return None;
                }
                let points: Vec<PointI> = points
                    .iter()
                    .map(|[x, y]| PointI {
                        x: (x.clamp(0.0, 1.0) * (width.max(1) - 1) as f64).round() as i32,
                        y: (y.clamp(0.0, 1.0) * (height.max(1) - 1) as f64).round() as i32,
                    })
                    .collect();
                let region =
                    unsafe { CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING) };
                (!region.is_null()).then_some(region)
            }
            WindowShapeSpec::Mask { rows, spans } => mask_region(*rows, width, height, spans),
        }
    }

    pub fn apply(
        hwnd: *mut c_void,
        spec: Option<&WindowShapeSpec>,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<(), String> {
        let Some(spec) = spec else {
            let ok = unsafe { SetWindowRgn(hwnd, std::ptr::null_mut(), 1) };
            return if ok != 0 {
                Ok(())
            } else {
                Err("창 영역 초기화(SetWindowRgn)에 실패했습니다.".to_string())
            };
        };
        let w = width.max(1) as i32;
        let h = height.max(1) as i32;
        let mut region = build_region(spec, w, h, scale);
        if region.is_none() {
            if matches!(spec, WindowShapeSpec::Mask { .. }) {
                // Fallback: never leave the window unshaped because of a bad mask.
                eprintln!("[shape] 마스크 영역을 만들지 못해 14px 둥근 사각형으로 폴백합니다");
                region = build_region(&WindowShapeSpec::RoundedRect { radius: 14.0 }, w, h, scale);
            }
        }
        let Some(region) = region else {
            return Err("창 모양 영역을 만들지 못했습니다.".to_string());
        };
        let ok = unsafe { SetWindowRgn(hwnd, region, 1) };
        if ok == 0 {
            unsafe { DeleteObject(region) };
            return Err("창 영역 적용(SetWindowRgn)에 실패했습니다.".to_string());
        }
        Ok(())
    }
}
