//! Native Windows file dialogs with file-type filters (`IFileOpenDialog` /
//! `IFileSaveDialog`). GPUI's generic `prompt_for_paths` /
//! `prompt_for_new_path` cannot pre-filter extensions, so the commands that
//! pick one kind of file (theme JSON, skin images, M3U playlists) use these
//! dialogs instead; folder pickers keep using GPUI's platform dialog.
//!
//! The modal dialog runs on its own thread (STA COM) with the app window as
//! owner, like GPUI's own platform dialogs: the UI thread keeps pumping
//! messages, so GPUI never re-enters its own state while the dialog is open.
//! The outcome is written to a shared slot that a GPUI task polls (50 ms
//! timer) — see `MomsoryApp::run_file_dialog`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One entry of the dialog's file-type combo box, e.g.
/// `FileFilter { label: "테마 JSON (*.json)", patterns: &["*.json"] }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub label: &'static str,
    /// Win32 wildcard patterns joined with `;` for the dialog
    /// (e.g. `&["*.svg", "*.png"]`).
    pub patterns: &'static [&'static str],
}

/// Shared result slot written by the dialog thread and polled by the UI task.
/// `Ok(Some(paths))` = picked, `Ok(None)` = cancelled by the user.
#[derive(Clone, Default)]
pub struct DialogOutcome {
    slot: Arc<Mutex<Option<Result<Option<Vec<PathBuf>>, String>>>>,
}

impl DialogOutcome {
    /// Returns the dialog result once the dialog thread finished.
    pub fn take(&self) -> Option<Result<Option<Vec<PathBuf>>, String>> {
        self.slot.lock().ok().and_then(|mut slot| slot.take())
    }

    fn set(&self, value: Result<Option<Vec<PathBuf>>, String>) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(value);
        }
    }
}

/// Opens a filtered "open file" dialog on a dedicated thread. `owner_hwnd`
/// is the app window (`0` = unowned); `filters` are pre-selected in combo
/// order (the first entry is the default); `allow_multiple` enables
/// multi-selection of existing files (filesystem items only).
pub fn open_files(
    owner_hwnd: isize,
    title: &'static str,
    filters: &'static [FileFilter],
    initial_dir: Option<PathBuf>,
    allow_multiple: bool,
) -> DialogOutcome {
    let outcome = DialogOutcome::default();
    let slot = outcome.clone();
    let spawned = std::thread::Builder::new()
        .name("momsory-file-dialog".to_string())
        .spawn(move || {
            #[cfg(windows)]
            slot.set(imp::run_open(
                owner_hwnd,
                title,
                filters,
                initial_dir,
                allow_multiple,
            ));
            #[cfg(not(windows))]
            {
                let _ = (owner_hwnd, title, filters, initial_dir, allow_multiple);
                slot.set(Err(
                    "네이티브 파일 대화상자는 Windows에서만 지원합니다".to_string()
                ));
            }
        });
    if let Err(error) = spawned {
        outcome.set(Err(format!(
            "파일 대화상자 스레드를 시작하지 못했습니다: {error}"
        )));
    }
    outcome
}

/// Opens a filtered "save file" dialog on a dedicated thread. When the user
/// types a name without extension, Windows appends `default_extension`.
pub fn save_file(
    owner_hwnd: isize,
    title: &'static str,
    filters: &'static [FileFilter],
    default_extension: &'static str,
    initial_dir: Option<PathBuf>,
    suggested_name: Option<String>,
) -> DialogOutcome {
    let outcome = DialogOutcome::default();
    let slot = outcome.clone();
    let spawned = std::thread::Builder::new()
        .name("momsory-file-dialog".to_string())
        .spawn(move || {
            #[cfg(windows)]
            slot.set(imp::run_save(
                owner_hwnd,
                title,
                filters,
                default_extension,
                initial_dir,
                suggested_name,
            ));
            #[cfg(not(windows))]
            {
                let _ = (
                    owner_hwnd,
                    title,
                    filters,
                    default_extension,
                    initial_dir,
                    suggested_name,
                );
                slot.set(Err(
                    "네이티브 파일 대화상자는 Windows에서만 지원합니다".to_string()
                ));
            }
        });
    if let Err(error) = spawned {
        outcome.set(Err(format!(
            "파일 대화상자 스레드를 시작하지 못했습니다: {error}"
        )));
    }
    outcome
}

#[cfg(windows)]
mod imp {
    use super::{FileFilter, PathBuf};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog,
        IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, PCWSTR};

    /// Balances `CoInitializeEx` on the dialog thread (STA + no OLE1 DDE).
    struct ComGuard {
        uninit: bool,
    }

    impl ComGuard {
        fn new() -> Self {
            let result =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            Self {
                uninit: result.is_ok(),
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn owner_hwnd(owner: isize) -> Option<HWND> {
        if owner != 0 {
            Some(HWND(owner as *mut std::ffi::c_void))
        } else {
            None
        }
    }

    fn is_cancelled(error: &windows::core::Error) -> bool {
        error.code() == HRESULT::from_win32(ERROR_CANCELLED.0)
    }

    /// Applies the settings shared by the open and save dialogs: title,
    /// options, initial folder, suggested file name and file-type filters.
    fn configure(
        dialog: &IFileDialog,
        title: &str,
        filters: &[FileFilter],
        initial_dir: Option<&std::path::Path>,
        suggested_name: Option<&str>,
        options: FILEOPENDIALOGOPTIONS,
    ) -> Result<(), String> {
        unsafe {
            let title_w = wide(title);
            dialog
                .SetTitle(PCWSTR(title_w.as_ptr()))
                .map_err(|error| format!("대화상자 제목을 설정하지 못했습니다: {error}"))?;
            let current = dialog
                .GetOptions()
                .map_err(|error| format!("대화상자 옵션을 읽지 못했습니다: {error}"))?;
            dialog
                .SetOptions(current | options)
                .map_err(|error| format!("대화상자 옵션을 설정하지 못했습니다: {error}"))?;
            if let Some(name) = suggested_name.filter(|name| !name.is_empty()) {
                let name_w = wide(name);
                let _ = dialog.SetFileName(PCWSTR(name_w.as_ptr()));
            }
            if let Some(dir) = initial_dir.map(|dir| dir.to_string_lossy().to_string()) {
                if !dir.is_empty() {
                    let dir_w = wide(&dir);
                    if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                        PCWSTR(dir_w.as_ptr()),
                        None,
                    ) {
                        let _ = dialog.SetFolder(&folder);
                    }
                }
            }
            if !filters.is_empty() {
                // The wide buffers stay alive until SetFileTypes returns;
                // the dialog copies the specs.
                let labels: Vec<Vec<u16>> = filters.iter().map(|f| wide(f.label)).collect();
                let specs: Vec<Vec<u16>> = filters
                    .iter()
                    .map(|f| wide(&f.patterns.join(";")))
                    .collect();
                let raw: Vec<COMDLG_FILTERSPEC> = labels
                    .iter()
                    .zip(specs.iter())
                    .map(|(label, spec)| COMDLG_FILTERSPEC {
                        pszName: PCWSTR(label.as_ptr()),
                        pszSpec: PCWSTR(spec.as_ptr()),
                    })
                    .collect();
                dialog
                    .SetFileTypes(&raw)
                    .map_err(|error| format!("파일 형식 필터를 설정하지 못했습니다: {error}"))?;
                let _ = dialog.SetFileTypeIndex(1);
            }
        }
        Ok(())
    }

    fn item_path(item: &IShellItem) -> Result<PathBuf, String> {
        let ptr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
            .map_err(|error| format!("선택한 항목의 경로를 읽지 못했습니다: {error}"))?;
        let text = unsafe { ptr.to_string() };
        unsafe { CoTaskMemFree(Some(ptr.0 as *const std::ffi::c_void)) };
        let text = text.map_err(|error| format!("경로 인코딩 오류: {error}"))?;
        Ok(PathBuf::from(text))
    }

    pub(super) fn run_open(
        owner: isize,
        title: &'static str,
        filters: &'static [FileFilter],
        initial_dir: Option<PathBuf>,
        allow_multiple: bool,
    ) -> Result<Option<Vec<PathBuf>>, String> {
        let _com = ComGuard::new();
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }
                .map_err(|error| format!("파일 열기 대화상자를 만들지 못했습니다: {error}"))?;
        let mut options =
            FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST | FOS_NOCHANGEDIR;
        if allow_multiple {
            options |= FOS_ALLOWMULTISELECT;
        }
        configure(
            &dialog,
            title,
            filters,
            initial_dir.as_deref(),
            None,
            options,
        )?;
        match unsafe { dialog.Show(owner_hwnd(owner)) } {
            Ok(()) => {}
            Err(error) if is_cancelled(&error) => return Ok(None),
            Err(error) => return Err(format!("파일 열기 대화상자 오류: {error}")),
        }
        let results = unsafe { dialog.GetResults() }
            .map_err(|error| format!("선택한 파일을 읽지 못했습니다: {error}"))?;
        let count = unsafe { results.GetCount() }
            .map_err(|error| format!("선택한 파일 수를 읽지 못했습니다: {error}"))?;
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let item = unsafe { results.GetItemAt(index) }
                .map_err(|error| format!("선택한 파일을 읽지 못했습니다: {error}"))?;
            paths.push(item_path(&item)?);
        }
        if paths.is_empty() {
            Ok(None)
        } else {
            Ok(Some(paths))
        }
    }

    pub(super) fn run_save(
        owner: isize,
        title: &'static str,
        filters: &'static [FileFilter],
        default_extension: &'static str,
        initial_dir: Option<PathBuf>,
        suggested_name: Option<String>,
    ) -> Result<Option<Vec<PathBuf>>, String> {
        let _com = ComGuard::new();
        let dialog: IFileSaveDialog =
            unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }
                .map_err(|error| format!("파일 저장 대화상자를 만들지 못했습니다: {error}"))?;
        let options =
            FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT | FOS_NOCHANGEDIR;
        configure(
            &dialog,
            title,
            filters,
            initial_dir.as_deref(),
            suggested_name.as_deref(),
            options,
        )?;
        if !default_extension.is_empty() {
            let ext_w = wide(default_extension.trim_start_matches('.'));
            let _ = unsafe { dialog.SetDefaultExtension(PCWSTR(ext_w.as_ptr())) };
        }
        match unsafe { dialog.Show(owner_hwnd(owner)) } {
            Ok(()) => {}
            Err(error) if is_cancelled(&error) => return Ok(None),
            Err(error) => return Err(format!("파일 저장 대화상자 오류: {error}")),
        }
        let item = unsafe { dialog.GetResult() }
            .map_err(|error| format!("저장할 경로를 읽지 못했습니다: {error}"))?;
        Ok(Some(vec![item_path(&item)?]))
    }
}
