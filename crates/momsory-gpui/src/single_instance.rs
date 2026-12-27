//! Single-instance guard and main-window activation via Win32.
//!
//! The first `momsory-gpui` process for a config folder creates a named
//! `Local\momsory-gpui-<hash>` mutex (hash of the normalized config/state
//! folder path, so portable and installed profiles can run side by side) and,
//! once its window exists, writes `{"pid":…,"hwnd":…}` to
//! `<config dir>/gpui-instance.lock`.
//!
//! A second launch with the same config folder gets `ERROR_ALREADY_EXISTS`,
//! reads that file (waiting briefly while the first instance is still creating
//! its window), restores/shows and foregrounds the existing window with
//! `ShowWindowAsync` + `BringWindowToTop` + `SetForegroundWindow`, and exits
//! without creating a window. A stale lock file from a crashed process is
//! ignored because the mutex is released by the OS on exit; the new first
//! instance simply overwrites the file.

use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct InstanceInfo {
    pid: u32,
    hwnd: isize,
}

/// FNV-1a 64-bit hash of the normalized instance path (case-insensitive on
/// Windows) used to name the per-profile mutex.
fn instance_mutex_name(instance_path: &Path) -> String {
    let normalized = instance_path
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in normalized.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("Local\\momsory-gpui-{hash:016x}")
}

pub struct SingleInstanceGuard {
    #[cfg(windows)]
    mutex: *mut c_void,
    instance_path: PathBuf,
    already_running: bool,
    owns_file: bool,
}

impl SingleInstanceGuard {
    /// Creates (or opens) the per-profile mutex. When `already_running()` is
    /// true the caller should call [`focus_existing`] and exit.
    pub fn acquire(instance_path: &Path) -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
            use windows_sys::Win32::System::Threading::CreateMutexW;
            let name = instance_mutex_name(instance_path);
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
            let already_running =
                !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            Self {
                mutex: handle,
                instance_path: instance_path.to_path_buf(),
                already_running,
                owns_file: false,
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                instance_path: instance_path.to_path_buf(),
                already_running: false,
                owns_file: false,
            }
        }
    }

    pub fn already_running(&self) -> bool {
        self.already_running
    }

    /// Publishes this process' pid and main window handle so a second launch
    /// can activate the existing window.
    pub fn publish_window(&mut self, hwnd: isize) {
        if self.already_running || hwnd == 0 {
            return;
        }
        let info = InstanceInfo {
            pid: std::process::id(),
            hwnd,
        };
        if let Some(parent) = self.instance_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&info) {
            if std::fs::write(&self.instance_path, json).is_ok() {
                self.owns_file = true;
            }
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.mutex.is_null() {
            use windows_sys::Win32::Foundation::CloseHandle;
            unsafe { CloseHandle(self.mutex) };
        }
        if self.owns_file {
            // Only remove the file if it still describes this process.
            let ours = std::fs::read_to_string(&self.instance_path)
                .ok()
                .and_then(|text| serde_json::from_str::<InstanceInfo>(&text).ok())
                .is_some_and(|info| info.pid == std::process::id());
            if ours {
                let _ = std::fs::remove_file(&self.instance_path);
            }
        }
    }
}

/// Hides (to tray) or shows/restores a top-level window by raw handle.
pub fn hide_window(hwnd: isize) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, SW_HIDE, ShowWindowAsync};
        if hwnd != 0 {
            unsafe {
                let hwnd = hwnd as _;
                if IsWindow(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_HIDE);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Shows, restores and foregrounds a window by raw handle.
pub fn show_window(hwnd: isize) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, IsIconic, IsWindow, SW_RESTORE, SW_SHOW, SetForegroundWindow,
            ShowWindowAsync,
        };
        if hwnd == 0 {
            return;
        }
        unsafe {
            let hwnd = hwnd as _;
            if IsWindow(hwnd) == 0 {
                return;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            } else {
                ShowWindowAsync(hwnd, SW_SHOW);
            }
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

#[cfg(windows)]
fn find_window_for_pid(pid: u32) -> Option<isize> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search {
        pid: u32,
        found: isize,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> i32 {
        let search = unsafe { &mut *(lparam as *mut Search) };
        if search.found != 0 {
            return 1;
        }
        let mut window_pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut window_pid) };
        if window_pid == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            search.found = hwnd as isize;
            return 0;
        }
        1
    }
    let mut search = Search { pid, found: 0 };
    unsafe {
        EnumWindows(Some(callback), &mut search as *mut Search as LPARAM);
    }
    (search.found != 0).then_some(search.found)
}

/// Activates the window of an already running instance described by the lock
/// file (waiting up to 2.5 s for the first instance to publish its window).
/// Returns true when an existing window was found and activated.
pub fn focus_existing(instance_path: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        let deadline = Instant::now() + Duration::from_millis(2500);
        loop {
            if let Ok(text) = std::fs::read_to_string(instance_path) {
                if let Ok(info) = serde_json::from_str::<InstanceInfo>(&text) {
                    if info.hwnd != 0 && unsafe { IsWindow(info.hwnd as _) } != 0 {
                        show_window(info.hwnd);
                        return true;
                    }
                    if info.pid != 0 {
                        if let Some(hwnd) = find_window_for_pid(info.pid) {
                            show_window(hwnd);
                            return true;
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = instance_path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{SingleInstanceGuard, instance_mutex_name};
    use std::path::Path;

    #[test]
    fn mutex_name_is_stable_and_case_insensitive() {
        let a = instance_mutex_name(Path::new(
            r"C:\Users\Zagk\AppData\Local\momsory-gpui\instance.lock",
        ));
        let b = instance_mutex_name(Path::new(
            r"c:/users/zagk/appdata/local/momsory-gpui/instance.lock",
        ));
        assert_eq!(a, b);
        assert!(a.starts_with(r"Local\momsory-gpui-"));
        assert_eq!(a.len(), r"Local\momsory-gpui-".len() + 16);
        let other = instance_mutex_name(Path::new(r"D:\portable\instance.lock"));
        assert_ne!(a, other);
    }

    #[test]
    fn second_guard_for_the_same_path_sees_already_running() {
        let dir = std::env::temp_dir().join(format!("momsory-single-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let lock_path = dir.join("gpui-instance.lock");
        let _ = std::fs::remove_file(&lock_path);
        let first = SingleInstanceGuard::acquire(&lock_path);
        assert!(!first.already_running());
        let second = SingleInstanceGuard::acquire(&lock_path);
        assert!(second.already_running());
        let other = SingleInstanceGuard::acquire(&dir.join("other-instance.lock"));
        assert!(!other.already_running());
        drop(second);
        drop(other);
        drop(first);
        // A fresh guard after the first one is gone becomes primary again.
        let again = SingleInstanceGuard::acquire(&lock_path);
        assert!(!again.already_running());
        drop(again);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn publish_window_writes_file_and_drop_removes_it() {
        let dir = std::env::temp_dir().join(format!("momsory-single-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let lock_path = dir.join("gpui-instance.lock");
        let _ = std::fs::remove_file(&lock_path);
        {
            let mut guard = SingleInstanceGuard::acquire(&lock_path);
            assert!(!lock_path.exists());
            guard.publish_window(0);
            assert!(!lock_path.exists());
            guard.publish_window(12345);
            let text = std::fs::read_to_string(&lock_path).expect("lock file");
            let value: serde_json::Value = serde_json::from_str(&text).expect("lock json");
            assert_eq!(value["hwnd"], serde_json::json!(12345));
            assert_eq!(value["pid"], serde_json::json!(std::process::id()));
        }
        assert!(!lock_path.exists(), "drop removes the instance file");
        let _ = std::fs::remove_dir_all(dir);
    }
}
