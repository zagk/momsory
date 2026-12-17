//! Moves files to the Windows Recycle Bin (`SHFileOperationW` with
//! `FOF_ALLOWUNDO`), so deleting songs/folders from the player is recoverable.

use std::path::{Path, PathBuf};

/// Windows shell APIs reject `\\?\` verbatim paths; convert them back to the
/// plain drive/UNC form before deleting.
#[cfg(windows)]
fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

#[cfg(windows)]
pub(crate) fn move_to_recycle_bin(paths: &[PathBuf]) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: *mut c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *mut u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(operation: *mut ShFileOpStructW) -> i32;
    }

    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;

    let mut from: Vec<u16> = Vec::new();
    for path in paths {
        from.extend(plain_path(path).as_os_str().encode_wide());
        from.push(0);
    }
    if from.is_empty() {
        return Ok(());
    }
    // pFrom is a double-NUL-terminated list of paths.
    from.push(0);

    let mut operation = ShFileOpStructW {
        hwnd: std::ptr::null_mut(),
        w_func: FO_DELETE,
        p_from: from.as_ptr(),
        p_to: std::ptr::null_mut(),
        f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code == 0 && operation.f_any_operations_aborted == 0 {
        Ok(())
    } else {
        Err(format!("휴지통으로 이동하지 못했습니다 (Win32 오류 {code})"))
    }
}

#[cfg(not(windows))]
pub(crate) fn move_to_recycle_bin(paths: &[PathBuf]) -> Result<(), String> {
    for path in paths {
        std::fs::remove_file(path)
            .map_err(|error| format!("파일을 삭제하지 못했습니다: {error}"))?;
    }
    Ok(())
}
