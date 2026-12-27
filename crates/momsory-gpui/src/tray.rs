//! Win32 notification-area (tray) icon for the GPUI prototype.
//!
//! A dedicated thread owns a hidden top-level message window
//! (`MomsoryGpuiTrayWindow`) created with `RegisterClassW`/`CreateWindowExW`,
//! registers a `Shell_NotifyIconW(NIM_ADD)` icon with a 32×32 programmatically
//! drawn amber music-note glyph (no icon resource needed), and pumps
//! `GetMessageW`/`DispatchMessageW`. The window procedure decodes tray
//! callbacks: left click/double click queues [`TrayAction::Show`], right click
//! opens a popup menu (`momsory 열기`, `재생 / 일시정지`, `다음 곡`,
//! `이전 곡`, `종료`), and `TaskbarCreated` (Explorer restart) re-adds the
//! icon. Actions are pushed into a shared queue that the GPUI app drains in
//! `on_tick`. Dropping [`TrayHandle`] posts `WM_CLOSE` to the window, waits for
//! the thread (`NIM_DELETE`, `DestroyIcon`, message loop exit) and joins it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub const TRAY_WINDOW_CLASS: &str = "MomsoryGpuiTrayWindow";

const TRAY_ICON_ID: u32 = 1;
const WM_TRAY_CALLBACK: u32 = 0x8000 + 0x51;
const WM_TRAY_UPDATE: u32 = 0x8000 + 0x52;
/// Maximum UTF-16 units (without the terminator) for NOTIFYICONDATAW.szTip.
pub const TOOLTIP_MAX_UNITS: usize = 127;
/// Maximum UTF-16 units for NOTIFYICONDATAW.szInfoTitle / szInfo.
pub const INFO_TITLE_MAX_UNITS: usize = 63;
pub const INFO_MAX_UNITS: usize = 255;

const CMD_SHOW: u32 = 1;
const CMD_TOGGLE_PLAY: u32 = 2;
const CMD_NEXT: u32 = 3;
const CMD_PREV: u32 = 4;
const CMD_QUIT: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    TogglePlay,
    Next,
    Prev,
    Quit,
}

struct Shared {
    actions: Mutex<VecDeque<TrayAction>>,
    tooltip: Mutex<String>,
    balloon: Mutex<Option<(String, String)>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            actions: Mutex::new(VecDeque::new()),
            tooltip: Mutex::new("momsory".to_string()),
            balloon: Mutex::new(None),
        }
    }

    fn push(&self, action: TrayAction) {
        if let Ok(mut queue) = self.actions.lock() {
            if queue.len() < 32 {
                queue.push_back(action);
            }
        }
    }

    fn drain(&self) -> Vec<TrayAction> {
        self.actions
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

/// Clone-able handle for updating the tray while it is running (tooltip,
/// balloon). Obtained from [`TrayHandle::client`]; posting is non-blocking.
#[derive(Clone)]
pub struct TrayClient {
    shared: Arc<Shared>,
    hwnd: isize,
}

impl TrayClient {
    /// Sets the hover tooltip (truncated to the 127 UTF-16 unit shell limit).
    pub fn set_tooltip(&self, text: &str) {
        if let Ok(mut tooltip) = self.shared.tooltip.lock() {
            if *tooltip == text {
                return;
            }
            *tooltip = text.to_string();
        }
        post_tray_update(self.hwnd);
    }

    /// Queues a tray balloon notification (title + body).
    pub fn notify(&self, title: &str, body: &str) {
        if let Ok(mut balloon) = self.shared.balloon.lock() {
            *balloon = Some((title.to_string(), body.to_string()));
        }
        post_tray_update(self.hwnd);
    }
}

#[cfg(windows)]
fn post_tray_update(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as _,
                WM_TRAY_UPDATE,
                0,
                0,
            );
        }
    }
}

#[cfg(not(windows))]
fn post_tray_update(_hwnd: isize) {}

pub struct TrayHandle {
    shared: Arc<Shared>,
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TrayHandle {
    /// Starts the tray thread and waits until the icon was registered.
    pub fn start() -> Result<Self, String> {
        #[cfg(not(windows))]
        {
            Err("트레이 아이콘은 Windows에서만 지원합니다".to_string())
        }
        #[cfg(windows)]
        {
            use std::sync::mpsc;
            let shared = Arc::new(Shared::new());
            let thread_shared = shared.clone();
            let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
            let thread = std::thread::Builder::new()
                .name("momsory-tray".to_string())
                .spawn(move || {
                    if let Err(error) = run_tray_thread(thread_shared, &ready_tx) {
                        let _ = ready_tx.send(Err(error));
                    }
                })
                .map_err(|error| format!("트레이 스레드를 만들지 못했습니다: {error}"))?;
            match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(Ok(hwnd)) => Ok(Self {
                    shared,
                    hwnd,
                    thread: Some(thread),
                }),
                Ok(Err(error)) => {
                    let _ = thread.join();
                    Err(error)
                }
                Err(error) => Err(format!("트레이 초기화 시간 초과: {error}")),
            }
        }
    }

    /// Raw HWND of the hidden tray message window (kept for diagnostics).
    #[allow(dead_code)]
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Clone-able client for tooltip/balloon updates.
    pub fn client(&self) -> TrayClient {
        TrayClient {
            shared: self.shared.clone(),
            hwnd: self.hwnd,
        }
    }

    /// Drains queued tray actions in order (called by the GPUI tick).
    pub fn take_actions(&self) -> Vec<TrayAction> {
        self.shared.drain()
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as _, WM_CLOSE, 0, 0);
                }
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct ThreadState {
    shared: Arc<Shared>,
    hicon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    taskbar_created_message: u32,
}

#[cfg(windows)]
thread_local! {
    static TRAY_STATE: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
}

#[cfg(windows)]
fn push_action(action: TrayAction) {
    TRAY_STATE.with(|state| {
        if let Some(state) = state.borrow().as_ref() {
            state.shared.push(action);
        }
    });
}

#[cfg(windows)]
fn action_for_command(command: u32) -> Option<TrayAction> {
    match command {
        CMD_SHOW => Some(TrayAction::Show),
        CMD_TOGGLE_PLAY => Some(TrayAction::TogglePlay),
        CMD_NEXT => Some(TrayAction::Next),
        CMD_PREV => Some(TrayAction::Prev),
        CMD_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

/// Copies `text` into a NUL-padded UTF-16 shell buffer, keeping at most
/// `buffer.len() - 1` units (127 for szTip, 63 for szInfoTitle, 255 for szInfo).
fn copy_wide_units(text: &str, buffer: &mut [u16]) {
    let max_units = buffer.len().saturating_sub(1);
    let mut written = 0usize;
    for unit in text.encode_utf16() {
        if written >= max_units {
            break;
        }
        buffer[written] = unit;
        written += 1;
    }
    if written < buffer.len() {
        buffer[written] = 0;
    }
}

#[cfg(windows)]
fn current_tooltip(shared: &Shared) -> String {
    shared
        .tooltip
        .lock()
        .map(|tip| tip.clone())
        .unwrap_or_else(|_| "momsory".to_string())
}

#[cfg(windows)]
fn make_notify_icon_data(
    hwnd: isize,
    hicon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
) -> windows_sys::Win32::UI::Shell::NOTIFYICONDATAW {
    use windows_sys::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW};
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd as _;
    data.uID = TRAY_ICON_ID;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY_CALLBACK;
    data.hIcon = hicon;
    debug_assert_eq!(data.szTip.len() - 1, TOOLTIP_MAX_UNITS);
    debug_assert_eq!(data.szInfoTitle.len() - 1, INFO_TITLE_MAX_UNITS);
    debug_assert_eq!(data.szInfo.len() - 1, INFO_MAX_UNITS);
    data
}

/// Rebuilds the icon data with the current tooltip (and an optional queued
/// balloon) and pushes it with `NIM_MODIFY`.
#[cfg(windows)]
fn apply_tray_update(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Shell::{
        NIF_INFO, NIF_TIP, NIIF_INFO, NIM_MODIFY, Shell_NotifyIconW,
    };
    // Copy what we need out of the thread-local state before calling into the
    // shell, so a re-entrant message can never hit a borrowed RefCell.
    let Some((hicon, tooltip, balloon)) = TRAY_STATE.with(|state| {
        let borrow = state.borrow();
        let state = borrow.as_ref()?;
        let balloon = state
            .shared
            .balloon
            .lock()
            .ok()
            .and_then(|mut balloon| balloon.take());
        Some((state.hicon, current_tooltip(&state.shared), balloon))
    }) else {
        return;
    };
    let mut data = make_notify_icon_data(hwnd as isize, hicon);
    copy_wide_units(&tooltip, &mut data.szTip);
    data.uFlags = NIF_TIP;
    if let Some((title, body)) = balloon {
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        copy_wide_units(&title, &mut data.szInfoTitle);
        copy_wide_units(&body, &mut data.szInfo);
    }
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

#[cfg(windows)]
fn run_tray_thread(
    shared: Arc<Shared>,
    ready: &std::sync::mpsc::Sender<Result<isize, String>>,
) -> Result<(), String> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{NIM_ADD, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyIcon, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
        RegisterWindowMessageW, TranslateMessage, WNDCLASSW, WS_OVERLAPPED,
    };
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = wide(TRAY_WINDOW_CLASS);
        let window_title = wide("momsory tray");
        let taskbar_created = wide("TaskbarCreated");
        let class = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(tray_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("트레이 메시지 창을 만들지 못했습니다".to_string());
        }
        let Some(hicon) = create_tray_icon() else {
            destroy_window_quiet(hwnd);
            return Err("트레이 아이콘 이미지를 만들지 못했습니다".to_string());
        };
        let taskbar_created_message = RegisterWindowMessageW(taskbar_created.as_ptr());
        let initial_tip = current_tooltip(&shared);
        TRAY_STATE.with(|state| {
            *state.borrow_mut() = Some(ThreadState {
                shared,
                hicon,
                taskbar_created_message,
            });
        });
        let mut data = make_notify_icon_data(hwnd as isize, hicon);
        copy_wide_units(&initial_tip, &mut data.szTip);
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            TRAY_STATE.with(|state| {
                *state.borrow_mut() = None;
            });
            DestroyIcon(hicon);
            destroy_window_quiet(hwnd);
            return Err("Shell_NotifyIconW(NIM_ADD)가 실패했습니다".to_string());
        }
        let _ = ready.send(Ok(hwnd as isize));

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        // WM_DESTROY already removed the icon; clean up the icon/state here.
        TRAY_STATE.with(|state| {
            *state.borrow_mut() = None;
        });
        DestroyIcon(hicon);
        destroy_window_quiet(hwnd);
        Ok(())
    }
}

#[cfg(windows)]
unsafe fn destroy_window_quiet(hwnd: windows_sys::Win32::Foundation::HWND) {
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) } != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn tray_wndproc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    use windows_sys::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
        WM_LBUTTONUP, WM_RBUTTONUP,
    };
    let taskbar_created = TRAY_STATE.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|state| state.taskbar_created_message)
            .unwrap_or(0)
    });
    if taskbar_created != 0 && msg == taskbar_created {
        // Explorer restarted: register the icon again with the current tip.
        TRAY_STATE.with(|state| {
            if let Some(state) = state.borrow().as_ref() {
                let mut data = make_notify_icon_data(hwnd as isize, state.hicon);
                copy_wide_units(&current_tooltip(&state.shared), &mut data.szTip);
                unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
            }
        });
        return 0;
    }
    match msg {
        WM_TRAY_UPDATE => {
            apply_tray_update(hwnd);
            0
        }
        WM_TRAY_CALLBACK => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => push_action(TrayAction::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => unsafe { show_tray_menu(hwnd) },
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            if let Some(action) = action_for_command((wparam & 0xFFFF) as u32) {
                push_action(action);
            }
            0
        }
        WM_DESTROY => {
            TRAY_STATE.with(|state| {
                if let Some(state) = state.borrow().as_ref() {
                    let data = make_notify_icon_data(hwnd as isize, state.hicon);
                    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
                }
            });
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(windows)]
unsafe fn show_tray_menu(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_SEPARATOR, MF_STRING,
        PostMessageW, SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
    };
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let show = wide("momsory 열기");
        let play = wide("재생 / 일시정지");
        let next = wide("다음 곡");
        let prev = wide("이전 곡");
        let quit = wide("종료");
        AppendMenuW(menu, MF_STRING, CMD_SHOW as usize, show.as_ptr());
        SetMenuDefaultItem(menu, CMD_SHOW, 0);
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PLAY as usize, play.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_NEXT as usize, next.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_PREV as usize, prev.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, quit.as_ptr());
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // Required so the popup menu closes when the user clicks elsewhere.
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if command > 0 {
            if let Some(action) = action_for_command(command as u32) {
                push_action(action);
            }
        }
    }
}

/// Point-in-rounded-rectangle test for the 32×32 tray glyph.
fn in_rounded_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> bool {
    if px < x0 || px > x1 || py < y0 || py > y1 {
        return false;
    }
    let cx = px.clamp(x0 + radius, x1 - radius);
    let cy = py.clamp(y0 + radius, y1 - radius);
    let (dx, dy) = (px - cx, py - cy);
    dx * dx + dy * dy <= radius * radius
}

fn in_polygon(px: f32, py: f32, points: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = points.len().saturating_sub(1);
    for i in 0..points.len() {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// The dark music note stamped on the amber badge.
fn in_note(px: f32, py: f32) -> bool {
    // Note head.
    let (hx, hy, hr) = (11.6_f32, 22.6_f32, 3.9_f32);
    let (dx, dy) = (px - hx, py - hy);
    if dx * dx + dy * dy <= hr * hr {
        return true;
    }
    // Stem.
    if (13.6..=16.1).contains(&px) && (8.4..=23.2).contains(&py) {
        return true;
    }
    // Flag.
    in_polygon(
        px,
        py,
        &[(15.7, 8.4), (24.0, 11.7), (24.0, 15.8), (15.7, 12.7)],
    )
}

/// Paints the 32×32 tray icon (amber rounded square + dark music note) into a
/// premultiplied BGRA buffer.
pub fn tray_icon_pixels() -> Vec<u8> {
    const SIZE: usize = 32;
    let accent = (255u32, 164u32, 43u32);
    let ink = (18u32, 24u32, 32u32);
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut badge = 0u32;
            let mut note = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                    if in_rounded_rect(px, py, 1.5, 1.5, 30.5, 30.5, 7.0) {
                        badge += 1;
                        if in_note(px, py) {
                            note += 1;
                        }
                    }
                }
            }
            if badge == 0 {
                continue;
            }
            let coverage = badge as f32 / 16.0;
            let ink_mix = note as f32 / badge as f32;
            let r = accent.0 as f32 * (1.0 - ink_mix) + ink.0 as f32 * ink_mix;
            let g = accent.1 as f32 * (1.0 - ink_mix) + ink.1 as f32 * ink_mix;
            let b = accent.2 as f32 * (1.0 - ink_mix) + ink.2 as f32 * ink_mix;
            let offset = (y * SIZE + x) * 4;
            // Premultiplied BGRA for the 32bpp DIB.
            pixels[offset] = (b * coverage).round() as u8;
            pixels[offset + 1] = (g * coverage).round() as u8;
            pixels[offset + 2] = (r * coverage).round() as u8;
            pixels[offset + 3] = (255.0 * coverage).round() as u8;
        }
    }
    pixels
}

#[cfg(windows)]
fn create_tray_icon() -> Option<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, RGBQUAD,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    const SIZE: i32 = 32;
    let pixels = tray_icon_pixels();
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(
            dc,
            &mut bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if color.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        let mask = CreateBitmap(SIZE, SIZE, 1, 1, std::ptr::null());
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color as _);
        DeleteObject(mask as _);
        DeleteDC(dc);
        (!icon.is_null()).then_some(icon)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TrayAction, action_for_command, copy_wide_units, in_note, in_rounded_rect, tray_icon_pixels,
    };

    #[test]
    fn icon_pixels_are_premultiplied_bgra_with_a_transparent_corner() {
        let pixels = tray_icon_pixels();
        assert_eq!(pixels.len(), 32 * 32 * 4);
        // (0,0) is outside the rounded badge -> fully transparent.
        assert_eq!(&pixels[0..4], &[0, 0, 0, 0]);
        // Pixel (26,24) is inside the badge but outside the note: opaque amber (B < R).
        let offset = (24 * 32 + 26) * 4;
        assert_eq!(pixels[offset + 3], 255);
        assert!(pixels[offset + 2] > 180, "red channel of amber badge");
        assert!(pixels[offset] < 90, "blue channel of amber badge");
        // Every pixel is premultiplied: color channels never exceed alpha.
        for chunk in pixels.chunks_exact(4) {
            assert!(chunk[0] <= chunk[3]);
            assert!(chunk[1] <= chunk[3]);
            assert!(chunk[2] <= chunk[3]);
        }
        // Note head pixel is dark.
        let head = (23 * 32 + 11) * 4;
        assert!(pixels[head + 2] < 60, "dark note head");
    }

    #[test]
    fn icon_shape_helpers_match_expected_regions() {
        assert!(!in_rounded_rect(0.5, 0.5, 1.5, 1.5, 30.5, 30.5, 7.0));
        assert!(in_rounded_rect(16.0, 16.0, 1.5, 1.5, 30.5, 30.5, 7.0));
        assert!(!in_note(5.0, 5.0));
        assert!(in_note(11.6, 22.6)); // head
        assert!(in_note(14.8, 15.0)); // stem
        assert!(in_note(20.0, 12.5)); // flag
    }

    #[test]
    fn shell_text_is_truncated_and_nul_terminated() {
        let long = "가".repeat(300);
        let mut tip = [1u16; super::TOOLTIP_MAX_UNITS + 1];
        copy_wide_units(&long, &mut tip);
        assert_eq!(tip[0], '가' as u16);
        assert_eq!(tip[super::TOOLTIP_MAX_UNITS - 1], '가' as u16);
        assert_eq!(tip[super::TOOLTIP_MAX_UNITS], 0);
        let mut title = [2u16; super::INFO_TITLE_MAX_UNITS + 1];
        copy_wide_units(&long, &mut title);
        assert_eq!(title[super::INFO_TITLE_MAX_UNITS - 1], '가' as u16);
        assert_eq!(title[super::INFO_TITLE_MAX_UNITS], 0);
        let mut info = [3u16; super::INFO_MAX_UNITS + 1];
        copy_wide_units(&long, &mut info);
        assert_eq!(info[super::INFO_MAX_UNITS - 1], '가' as u16);
        assert_eq!(info[super::INFO_MAX_UNITS], 0);

        let mut small = [1u16; 8];
        copy_wide_units("ab", &mut small);
        assert_eq!(&small[..4], &['a' as u16, 'b' as u16, 0, 1]);

        let mut exact = [9u16; 4];
        copy_wide_units("abc", &mut exact);
        assert_eq!(exact, ['a' as u16, 'b' as u16, 'c' as u16, 0]);

        // Surrogate pairs (emoji) count as two UTF-16 units and are clipped
        // without overflowing the buffer.
        let mut emoji = [7u16; 5];
        copy_wide_units("😀😀😀", &mut emoji);
        assert_eq!(emoji[4], 0);
        assert!(emoji[..4].iter().any(|unit| *unit == 0xD83D));
    }

    #[test]
    fn menu_commands_map_to_tray_actions() {
        assert_eq!(action_for_command(1), Some(TrayAction::Show));
        assert_eq!(action_for_command(2), Some(TrayAction::TogglePlay));
        assert_eq!(action_for_command(3), Some(TrayAction::Next));
        assert_eq!(action_for_command(4), Some(TrayAction::Prev));
        assert_eq!(action_for_command(5), Some(TrayAction::Quit));
        assert_eq!(action_for_command(0), None);
        assert_eq!(action_for_command(99), None);
    }
}
