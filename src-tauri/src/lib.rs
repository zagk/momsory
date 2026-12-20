use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_core::{
    read_cover_bytes, read_cover_thumb_bytes, AppCore, AppearanceScope, AppearanceSettings,
    CustomTemplate, LayoutConfig, COVER_THUMB_MAX_SIDE,
    LibraryView, PlayerState, PlaylistView, RepeatMode, ReplayGainMode, SkinBundle, SortKey,
    TickResult, Track,
};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_window_state::{AppHandleExt, StateFlags as WindowStateFlags};

mod smtc;
mod updater;
mod watcher;

struct CoreState(Mutex<AppCore>);

/// Cancellation flag shared with the background initial-scan worker thread.
#[derive(Clone)]
struct ScanState {
    cancel: Arc<AtomicBool>,
}

/// Owned by the main thread: SMTC/WinRT objects are created and updated there.
struct SmtcState(Mutex<Option<smtc::SmtcBridge>>);

/// Queues an SMTC update on the main thread (WinRT calls must stay there).
fn smtc_apply(handle: &AppHandle, update: smtc::SmtcUpdate) {
    let main_handle = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        let Some(state) = main_handle.try_state::<SmtcState>() else {
            return;
        };
        let mut guard = match state.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(bridge) = guard.as_mut() {
            bridge.apply_update(update);
        }
    });
}

/// Queues an SMTC timeline refresh on the main thread.
fn smtc_refresh(handle: &AppHandle, position_ms: u64) {
    let main_handle = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        let Some(state) = main_handle.try_state::<SmtcState>() else {
            return;
        };
        let mut guard = match state.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(bridge) = guard.as_mut() {
            bridge.refresh_position(position_ms);
        }
    });
}

fn lock_core<'a>(
    state: &'a State<'_, CoreState>,
) -> Result<std::sync::MutexGuard<'a, AppCore>, String> {
    state
        .0
        .lock()
        .map_err(|_| "core state is unavailable".to_string())
}

/// Runs an `AppCore` action from background entry points (tray menu, SMTC).
fn with_core(app: &AppHandle, action: impl FnOnce(&mut AppCore)) {
    if let Some(state) = app.try_state::<CoreState>() {
        let mut core = match state.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        action(&mut core);
    }
}

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Window state persisted across launches. `VISIBLE` is intentionally
/// excluded: closing the window only hides it to the tray, and it must
/// reappear normally on the next launch.
fn window_state_flags() -> WindowStateFlags {
    WindowStateFlags::SIZE | WindowStateFlags::POSITION | WindowStateFlags::MAXIMIZED
}

/// Saves the window state explicitly, then exits. Used by the tray menu and
/// the Ctrl+Q shortcut so state is flushed before the process winds down.
fn exit_app(app: &AppHandle) {
    let _ = app.save_window_state(window_state_flags());
    app.exit(0);
}

const TRAY_ID: &str = "main-tray";

/// Builds the Windows tray icon and its menu. The tray exists only while the
/// "종료 시 트레이" option is enabled; its 종료 item always fully exits.
fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "momsory 열기", true, None::<&str>)?;
    let play_item = MenuItem::with_id(app, "play_pause", "재생 / 일시정지", true, None::<&str>)?;
    let next_item = MenuItem::with_id(app, "next", "다음 곡", true, None::<&str>)?;
    let prev_item = MenuItem::with_id(app, "prev", "이전 곡", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &sep1,
            &play_item,
            &next_item,
            &prev_item,
            &sep2,
            &quit_item,
        ],
    )?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("momsory")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "play_pause" => with_core(app, |core| {
                let _ = core.toggle_pause();
            }),
            "next" => with_core(app, |core| {
                let _ = core.next_track();
            }),
            "prev" => with_core(app, |core| {
                let _ = core.prev_track();
            }),
            "quit" => exit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        tray = tray.icon(icon);
    }
    tray.build(app)?;
    Ok(())
}

/// Creates or removes the tray icon to match the `closeToTray` setting. With
/// the toggle off no tray icon remains, so closing the window exits normally.
fn sync_tray(app: &AppHandle, enabled: bool) {
    let exists = app.tray_by_id(TRAY_ID).is_some();
    if enabled && !exists {
        match setup_tray(app) {
            Ok(()) => eprintln!("[tray] 트레이 아이콘 표시"),
            Err(error) => eprintln!("[tray] 초기화 실패: {error}"),
        }
    } else if !enabled && exists {
        app.remove_tray_by_id(TRAY_ID);
        eprintln!("[tray] 트레이 아이콘 제거 (종료 시 트레이 꺼짐)");
    }
}

#[tauri::command]
fn get_state(state: State<'_, CoreState>) -> Result<PlayerState, String> {
    Ok(lock_core(&state)?.state())
}

/// Starts adding folders/files in a background worker so a huge folder never
/// blocks the UI thread or the core lock. Progress is exposed through
/// `PlayerState.scanning/scanProgress`; `cancel_scan` stops at the next file.
#[tauri::command]
fn add_paths(app: tauri::AppHandle, paths: Vec<String>) -> Result<(), String> {
    spawn_add_paths(app, paths, "both")
}

/// Library pane drop / Options folder add: register sources and scan into the
/// library catalog only (not appended to the playlist).
#[tauri::command]
fn add_library_paths(app: tauri::AppHandle, paths: Vec<String>) -> Result<(), String> {
    spawn_add_paths(app, paths, "library")
}

/// Playlist pane drop: scan paths directly into the playlist queue without
/// registering them as library sources.
#[tauri::command]
fn add_playlist_paths(app: tauri::AppHandle, paths: Vec<String>) -> Result<(), String> {
    spawn_add_paths(app, paths, "playlist")
}

/// Library -> playlist drag: append library tracks (by path) to the playlist
/// queue only, leaving the library catalog and sources untouched.
#[tauri::command]
fn add_library_paths_to_playlist(
    state: State<'_, CoreState>,
    paths: Vec<String>,
) -> Result<usize, String> {
    lock_core(&state)?.add_library_paths_to_playlist(&paths)
}

fn spawn_add_paths(app: tauri::AppHandle, paths: Vec<String>, target: &str) -> Result<(), String> {
    let request = {
        let state = app.state::<CoreState>();
        let mut core = lock_core(&state)?;
        match target {
            "library" => core.begin_library_scan(&paths)?,
            "playlist" => core.begin_playlist_scan(&paths)?,
            _ => core.begin_add_scan(&paths)?,
        }
    };
    let cancel = app.state::<ScanState>().cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("momsory-add-scan".into())
        .spawn(move || {
            let Some(state) = handle.try_state::<CoreState>() else {
                return;
            };
            let progress_handle = handle.clone();
            let mut last_report = std::time::Instant::now() - Duration::from_secs(1);
            let mut report = move |scanned: usize, total: usize| {
                let edge = scanned == 0 || scanned >= total;
                if !edge && last_report.elapsed() < Duration::from_millis(90) {
                    return;
                }
                last_report = std::time::Instant::now();
                if let Some(state) = progress_handle.try_state::<CoreState>() {
                    let mut core = match state.0.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    core.set_scan_progress(scanned, total);
                }
            };
            let outcome = app_core::run_add_paths_scan(request.clone(), &cancel, &mut report);
            drop(report);
            let scanned = outcome.scanned;
            let total = outcome.total;
            let cancelled = outcome.cancelled;
            let mut core = match state.0.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let added = core.finish_add_paths_scan(&request, outcome);
            eprintln!(
                "[scan] 음악 폴더 추가 {}: {scanned}/{total}곡 (+{added})",
                if cancelled { "취소" } else { "완료" },
            );
        });
    if let Err(error) = spawned {
        let state = app.state::<CoreState>();
        let mut core = lock_core(&state)?;
        core.abort_scan();
        return Err(format!("스캔 스레드 생성 실패: {error}"));
    }
    Ok(())
}

/// Returns raw image bytes (Tauri delivers them to JS as an ArrayBuffer) so the
/// UI can show folder artwork without exposing the filesystem to the WebView.
#[tauri::command]
fn read_cover(path: String) -> Result<tauri::ipc::Response, String> {
    read_cover_bytes(&path).map(tauri::ipc::Response::new)
}

/// Downscaled cover thumbnail for the UI (keeps renderer memory bounded).
/// Runs on the blocking pool so image decoding never stalls the window.
#[tauri::command]
async fn read_cover_thumb(path: String, max_side: Option<u32>) -> Result<tauri::ipc::Response, String> {
    let max_side = max_side.unwrap_or(COVER_THUMB_MAX_SIDE);
    tauri::async_runtime::spawn_blocking(move || {
        read_cover_thumb_bytes(&path, max_side).map(tauri::ipc::Response::new)
    })
    .await
    .map_err(|error| format!("커버 썸네일 작업 실패: {error}"))?
}

#[tauri::command]
fn play_index(state: State<'_, CoreState>, index: usize) -> Result<(), String> {
    lock_core(&state)?.play_index(index)
}

#[tauri::command]
fn play_library_path(state: State<'_, CoreState>, path: String) -> Result<(), String> {
    lock_core(&state)?.play_library_path(&path)
}

#[tauri::command]
fn toggle_pause(state: State<'_, CoreState>) -> Result<(), String> {
    lock_core(&state)?.toggle_pause()
}

#[tauri::command]
fn next_track(state: State<'_, CoreState>) -> Result<(), String> {
    lock_core(&state)?.next_track()
}

#[tauri::command]
fn prev_track(state: State<'_, CoreState>) -> Result<(), String> {
    lock_core(&state)?.prev_track()
}

#[tauri::command]
fn stop(state: State<'_, CoreState>) -> Result<(), String> {
    lock_core(&state)?.stop()
}

#[tauri::command]
fn seek(state: State<'_, CoreState>, position_ms: u64) -> Result<(), String> {
    lock_core(&state)?.seek(position_ms)
}

#[tauri::command]
fn set_volume(state: State<'_, CoreState>, volume: f32) -> Result<(), String> {
    lock_core(&state)?.set_volume(volume)
}

#[tauri::command]
fn set_repeat_mode(state: State<'_, CoreState>, mode: RepeatMode) -> Result<(), String> {
    lock_core(&state)?.set_repeat_mode(mode)
}

#[tauri::command]
fn set_shuffle(state: State<'_, CoreState>, enabled: bool) -> Result<(), String> {
    lock_core(&state)?.set_shuffle(enabled)
}

#[tauri::command]
fn set_eq_enabled(state: State<'_, CoreState>, enabled: bool) -> Result<(), String> {
    lock_core(&state)?.set_eq_enabled(enabled)
}

#[tauri::command]
fn set_eq_gains(state: State<'_, CoreState>, gains: [f32; 10]) -> Result<(), String> {
    lock_core(&state)?.set_eq_gains(gains)
}

#[tauri::command]
fn set_playlist_view(state: State<'_, CoreState>, view: PlaylistView) -> Result<(), String> {
    lock_core(&state)?.set_playlist_view(view)
}

#[tauri::command]
fn set_library_view(state: State<'_, CoreState>, view: LibraryView) -> Result<(), String> {
    lock_core(&state)?.set_library_view(view)
}

#[tauri::command]
fn set_layout(state: State<'_, CoreState>, layout: LayoutConfig) -> Result<(), String> {
    lock_core(&state)?.set_layout(layout)
}

/// Opens (or focuses) the Skin Maker in its own Tauri window so the main
/// window stays visible with live palette preview while editing.
#[tauri::command]
async fn open_skin_editor_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("skin-editor") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(
        &app,
        "skin-editor",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("momsory 스킨 메이커")
    .inner_size(1180.0, 780.0)
    .min_inner_size(900.0, 600.0)
    .center()
    .build()
    .map(|_| ())
    .map_err(|error| format!("스킨 메이커 창을 열 수 없습니다: {error}"))
}

#[tauri::command]
fn set_library_width(state: State<'_, CoreState>, width: f32) -> Result<(), String> {
    lock_core(&state)?.set_library_width(width)
}

#[tauri::command]
fn set_library_hidden(state: State<'_, CoreState>, hidden: bool) -> Result<(), String> {
    lock_core(&state)?.set_library_hidden(hidden)
}

#[tauri::command]
fn set_playlist_hidden(state: State<'_, CoreState>, hidden: bool) -> Result<(), String> {
    lock_core(&state)?.set_playlist_hidden(hidden)
}

#[tauri::command]
fn set_library_folder_order(
    state: State<'_, CoreState>,
    order: Vec<String>,
) -> Result<(), String> {
    lock_core(&state)?.set_library_folder_order(order)
}

#[tauri::command]
fn set_appearance(
    state: State<'_, CoreState>,
    scope: AppearanceScope,
    settings: AppearanceSettings,
) -> Result<(), String> {
    lock_core(&state)?.set_appearance(scope, settings)
}

#[tauri::command]
fn set_close_to_tray(
    app: AppHandle,
    state: State<'_, CoreState>,
    enabled: bool,
) -> Result<(), String> {
    lock_core(&state)?.set_close_to_tray(enabled)?;
    // Enable = tray icon available (X hides to tray); disable = tray removed
    // and closing the window exits the app completely.
    sync_tray(&app, enabled);
    app.emit("player:state", lock_core(&state)?.state())
        .map_err(|error| error.to_string())
}

/// Sets or clears the custom background color of one queued track.
#[tauri::command]
fn set_track_color(
    state: State<'_, CoreState>,
    track_id: String,
    color: Option<String>,
) -> Result<(), String> {
    lock_core(&state)?.set_track_color(&track_id, color.as_deref())
}

/// Removes a configured music folder/file source and its queued tracks.
#[tauri::command]
fn remove_source(state: State<'_, CoreState>, path: String) -> Result<bool, String> {
    lock_core(&state)?.remove_source(&path)
}

#[tauri::command]
fn remove_all_sources(state: State<'_, CoreState>) -> Result<usize, String> {
    lock_core(&state)?.remove_all_sources()
}

#[tauri::command]
fn set_spectrum_active(state: State<'_, CoreState>, active: bool) -> Result<(), String> {
    lock_core(&state)?.set_spectrum_active(active);
    Ok(())
}

#[tauri::command]
fn clear_error(state: State<'_, CoreState>) -> Result<(), String> {
    lock_core(&state)?.clear_error();
    Ok(())
}

#[tauri::command]
fn set_confirm_delete(state: State<'_, CoreState>, enabled: bool) -> Result<(), String> {
    lock_core(&state)?.set_confirm_delete(enabled)
}

#[tauri::command]
fn set_delete_to_trash(state: State<'_, CoreState>, enabled: bool) -> Result<(), String> {
    lock_core(&state)?.set_delete_to_trash(enabled)
}

/// Switches settings.json + library-index.sqlite3 between the executable's
/// folder (portable) and the app-data folder, copying the live data over.
#[tauri::command]
fn set_portable_storage(
    app: AppHandle,
    state: State<'_, CoreState>,
    enabled: bool,
) -> Result<(), String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
        .ok_or_else(|| "실행 파일 경로를 찾을 수 없습니다".to_string())?;
    let app_dir = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?;
    lock_core(&state)?.set_portable_storage(enabled, &exe_dir, &app_dir)?;
    app.emit("player:state", lock_core(&state)?.state())
        .map_err(|error| error.to_string())
}

/// Moves a queued track's audio file to the Recycle Bin and removes it.
#[tauri::command]
fn delete_track(state: State<'_, CoreState>, index: usize, to_trash: bool) -> Result<(), String> {
    lock_core(&state)?.delete_track_with_mode(index, to_trash)
}

/// Removes all queued tracks of a folder group; with `to_trash` their audio
/// files are moved to the Recycle Bin first.
#[tauri::command]
fn delete_folder(
    state: State<'_, CoreState>,
    folder_key: String,
    to_trash: bool,
) -> Result<usize, String> {
    lock_core(&state)?.delete_folder_with_mode(&folder_key, to_trash)
}

/// Deletes one library track: list-only hides it from the library (playlist is
/// preserved); with `to_trash` the audio file is moved to the Recycle Bin.
#[tauri::command]
fn delete_library_track(
    state: State<'_, CoreState>,
    path: String,
    to_trash: bool,
) -> Result<(), String> {
    lock_core(&state)?.delete_library_track_with_mode(&path, to_trash)
}

/// Deletes one library folder group; with `to_trash` its library audio files
/// are moved to the Recycle Bin first.
#[tauri::command]
fn delete_library_folder(
    state: State<'_, CoreState>,
    folder_key: String,
    to_trash: bool,
) -> Result<usize, String> {
    lock_core(&state)?.delete_library_folder_with_mode(&folder_key, to_trash)
}

#[tauri::command]
fn move_track(state: State<'_, CoreState>, from: usize, to: usize) -> Result<(), String> {
    lock_core(&state)?.move_track(from, to)
}

#[tauri::command]
fn move_folder(
    state: State<'_, CoreState>,
    folder_key: String,
    target_key: String,
    after: bool,
) -> Result<(), String> {
    lock_core(&state)?.move_folder(&folder_key, &target_key, after)
}

/// Opens Windows Explorer with the given file selected (the containing folder
/// is opened and the file is highlighted).
#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    let target = std::path::PathBuf::from(&path);
    if !target.exists() {
        return Err(format!("경로를 찾을 수 없습니다: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let escaped = target.to_string_lossy().replace('"', "");
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{escaped}\""))
            .spawn()
            .map_err(|error| format!("탐색기를 열 수 없습니다: {error}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("탐색기 열기는 Windows에서만 지원합니다".to_string())
    }
}

#[tauri::command]
fn sort_queue(state: State<'_, CoreState>, key: SortKey, descending: bool) -> Result<(), String> {
    lock_core(&state)?.sort_queue(key, descending)
}

/// Advanced playlist search (field filters, phrases, negation); returns queue indices.
#[tauri::command]
fn search_tracks(state: State<'_, CoreState>, query: String) -> Result<Vec<usize>, String> {
    Ok(lock_core(&state)?.search_queue(&query))
}

#[tauri::command]
fn save_smart_playlist(
    state: State<'_, CoreState>,
    name: String,
    query: String,
) -> Result<Vec<app_core::SmartPlaylist>, String> {
    lock_core(&state)?.save_smart_playlist(&name, &query)
}

#[tauri::command]
fn delete_smart_playlist(state: State<'_, CoreState>, name: String) -> Result<(), String> {
    lock_core(&state)?.delete_smart_playlist(&name)
}

#[tauri::command]
fn export_m3u(state: State<'_, CoreState>, path: String) -> Result<usize, String> {
    lock_core(&state)?.export_m3u(&path)
}

#[tauri::command]
fn import_m3u(state: State<'_, CoreState>, path: String) -> Result<Vec<Track>, String> {
    lock_core(&state)?.import_m3u(&path)
}

#[tauri::command]
fn sync_m3u_paths(state: State<'_, CoreState>) -> Result<Vec<String>, String> {
    Ok(lock_core(&state)?.sync_m3u_paths())
}

#[tauri::command]
fn get_skin_bundle(state: State<'_, CoreState>) -> Result<Option<SkinBundle>, String> {
    lock_core(&state)?.get_skin_bundle()
}

#[tauri::command]
fn set_skin(state: State<'_, CoreState>, id: String) -> Result<(), String> {
    lock_core(&state)?.set_skin(&id)
}

#[tauri::command]
fn get_skin_bundle_for(
    state: State<'_, CoreState>,
    id: String,
) -> Result<Option<SkinBundle>, String> {
    lock_core(&state)?.get_skin_bundle_for(&id)
}

#[tauri::command]
fn save_skin(
    state: State<'_, CoreState>,
    skin_json: String,
    assets: std::collections::HashMap<String, String>,
) -> Result<app_core::SkinInfo, String> {
    lock_core(&state)?.save_user_skin(&skin_json, &assets)
}

/// Moves a user skin folder to the Windows Recycle Bin (built-ins rejected).
#[tauri::command]
fn delete_skin(state: State<'_, CoreState>, id: String) -> Result<bool, String> {
    lock_core(&state)?.delete_user_skin(&id)
}

#[tauri::command]
fn set_plugin_enabled(
    state: State<'_, CoreState>,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    lock_core(&state)?.set_plugin_enabled(&id, enabled)
}

#[tauri::command]
fn set_plugin_param(
    state: State<'_, CoreState>,
    plugin_id: String,
    param_id: String,
    value: f32,
) -> Result<(), String> {
    lock_core(&state)?.set_plugin_param(&plugin_id, &param_id, value)
}

#[tauri::command]
fn get_visualizer_script(state: State<'_, CoreState>, id: String) -> Result<String, String> {
    lock_core(&state)?.get_visualizer_script(&id)
}

/// Searches and downloads album art off-lock (iTunes Search API), then applies
/// it to the queue folder and returns the result for the context menu.
#[tauri::command]
async fn find_cover_for_track(
    state: State<'_, CoreState>,
    track_id: String,
) -> Result<app_core::CoverResult, String> {
    let query = { lock_core(&state)?.cover_query_for_track(&track_id)? };
    let fetch_query = query.clone();
    let downloaded = tauri::async_runtime::spawn_blocking(move || {
        app_core::cover_finder::fetch_cover(&fetch_query)
    })
    .await
    .map_err(|error| format!("커버 검색 작업이 중단되었습니다: {error}"))??;
    let mut core = lock_core(&state)?;
    core.apply_downloaded_cover(&query, downloaded)
}

#[tauri::command]
fn get_vumeter_skins(
    state: State<'_, CoreState>,
    plugin_id: String,
) -> Result<app_core::VuMeterSkinsResponse, String> {
    lock_core(&state)?.get_vumeter_skins(&plugin_id)
}

#[tauri::command]
fn set_vumeter_skin(
    state: State<'_, CoreState>,
    plugin_id: String,
    skin_id: String,
) -> Result<app_core::VuMeterSkinBundle, String> {
    lock_core(&state)?.set_vumeter_skin(&plugin_id, &skin_id)
}

#[tauri::command]
fn set_replay_gain_mode(
    state: State<'_, CoreState>,
    mode: ReplayGainMode,
) -> Result<(), String> {
    lock_core(&state)?.set_replay_gain_mode(mode)
}

/// Fully exits the tray-resident app (window close alone only hides it).
#[tauri::command]
fn quit_app(app: AppHandle) {
    exit_app(&app);
}

#[tauri::command]
fn set_watch_folders(state: State<'_, CoreState>, enabled: bool) -> Result<(), String> {
    lock_core(&state)?.set_watch_folders(enabled)
}

/// Saves a user-defined container template ("symbol") from the skin maker.
#[tauri::command]
fn save_custom_template(
    state: State<'_, CoreState>,
    name: String,
    element_json: String,
) -> Result<Vec<CustomTemplate>, String> {
    let element: serde_json::Value = serde_json::from_str(&element_json)
        .map_err(|error| format!("템플릿 JSON이 올바르지 않습니다: {error}"))?;
    lock_core(&state)?.save_custom_template(&name, &element)
}

#[tauri::command]
fn delete_custom_template(
    state: State<'_, CoreState>,
    name: String,
) -> Result<Vec<CustomTemplate>, String> {
    lock_core(&state)?.delete_custom_template(&name)
}

/// Requests cancellation of the running initial background scan. Returns true
/// when a scan was running (the worker stops at the next file and applies the
/// tracks scanned so far).
#[tauri::command]
fn cancel_scan(
    core_state: State<'_, CoreState>,
    scan: State<'_, ScanState>,
) -> Result<bool, String> {
    let scanning = lock_core(&core_state)?.is_scanning();
    if scanning {
        scan.cancel.store(true, Ordering::SeqCst);
    }
    Ok(scanning)
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch()
        .is_enabled()
        .map_err(|error| error.to_string())
}

/// Enables/disables launch at login; returns the state actually registered
/// with the OS.
#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let manager = app.autolaunch();
    if enabled {
        manager.enable()
    } else {
        manager.disable()
    }
    .map_err(|error| error.to_string())?;
    manager.is_enabled().map_err(|error| error.to_string())
}

pub fn run() {
    tauri::Builder::default()
        // Must be registered first: a second launch hands its args to this
        // instance and exits, and the first instance restores its window.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(window_state_flags())
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Registers login autostart with `--hidden` so it starts in the tray.
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name("momsory")
                .arg("--hidden")
                .build(),
        )
        .setup(|app| {
            // Portable storage: when settings.json exists next to the executable
            // it wins over the Windows app-data folder (which keeps user
            // skins/plugins either way).
            let app_data_dir = app.path().app_config_dir().ok();
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(|parent| parent.to_path_buf()));
            let portable = exe_dir
                .as_ref()
                .is_some_and(|dir| dir.join("settings.json").is_file());
            let config_path = if portable {
                exe_dir.as_ref().map(|dir| dir.join("settings.json"))
            } else {
                app_data_dir.as_ref().map(|dir| dir.join("settings.json"))
            };
            // Start with an empty queue and scan the configured sources on a
            // worker thread: the window shows immediately with a loading state
            // (`PlayerState.scanning`), which matters for large libraries.
            // User skins live next to the executable (`<exe dir>/skins/<id>/`)
            // so skin makers can find and edit the folders directly.
            let skins_dir = exe_dir.as_ref().map(|dir| dir.join("skins"));
            let core = AppCore::new_deferred_with_storage_and_skins(
                config_path,
                app_data_dir,
                portable,
                skins_dir,
            )
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
            app.manage(CoreState(Mutex::new(core)));

            // Autostart at login passes `--hidden`: when close-to-tray is on,
            // stay hidden in the tray until the user opens the window.
            let close_to_tray = app
                .state::<CoreState>()
                .0
                .lock()
                .map(|core| core.close_to_tray())
                .unwrap_or(true);
            if close_to_tray && std::env::args().any(|arg| arg == "--hidden") {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

            // OS media overlay / hardware media keys (SMTC on Windows).
            let smtc_fallback = smtc::prepare_fallback_cover(app);
            let mut smtc_bridge = smtc::create(app, smtc_fallback);

            let (initial_state, initial_position_ms) = match app.state::<CoreState>().0.lock() {
                Ok(core) => (core.state(), core.current_position_ms().unwrap_or(0)),
                Err(poisoned) => {
                    let core = poisoned.into_inner();
                    (core.state(), core.current_position_ms().unwrap_or(0))
                }
            };
            if let Some(bridge) = smtc_bridge.as_mut() {
                bridge.apply_update(smtc::SmtcUpdate::from_state(
                    &initial_state,
                    initial_position_ms,
                ));
            }
            let has_smtc = smtc_bridge.is_some();
            app.manage(SmtcState(Mutex::new(smtc_bridge)));

            // Folder watcher: re-scans sources when files are added/removed.
            // The host loop syncs the watched list whenever sources or the
            // `watchFolders` setting change.
            let folder_watcher = watcher::FolderWatcher::spawn(app.handle().clone());
            let initial_watch_key = (initial_state.watch_folders, initial_state.sources.clone());
            // Watch from the start (no rescan scheduled: the background scan
            // below is the initial scan; events during it are flushed after).
            folder_watcher.watch_initial(if initial_watch_key.0 {
                initial_watch_key.1.clone()
            } else {
                Vec::new()
            });

            // Background initial scan: reads tags / the SQLite index off-lock,
            // reports scanned/total progress, honors cancellation, then applies
            // the queue in one step so the UI stays responsive.
            let scan_cancel = Arc::new(AtomicBool::new(false));
            app.manage(ScanState {
                cancel: scan_cancel.clone(),
            });
            let scan_handle = app.handle().clone();
            let cancel = scan_cancel.clone();
            let spawned_scan = std::thread::Builder::new()
                .name("momsory-scan".into())
                .spawn(move || {
                    cancel.store(false, Ordering::SeqCst);
                    let Some(state) = scan_handle.try_state::<CoreState>() else {
                        return;
                    };
                    let request = {
                        let mut core = match state.0.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        core.begin_scan()
                    };
                    // Progress callback (worker thread): throttled to ~10 Hz
                    // except for the first and the final tick.
                    let progress_handle = scan_handle.clone();
                    let mut last_report = std::time::Instant::now() - Duration::from_secs(1);
                    let mut report = move |scanned: usize, total: usize| {
                        let edge = scanned == 0 || scanned >= total;
                        if !edge && last_report.elapsed() < Duration::from_millis(90) {
                            return;
                        }
                        last_report = std::time::Instant::now();
                        if let Some(state) = progress_handle.try_state::<CoreState>() {
                            let mut core = match state.0.lock() {
                                Ok(guard) => guard,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            core.set_scan_progress(scanned, total);
                        }
                    };
                    let outcome = app_core::run_background_scan(request.clone(), &cancel, &mut report);
                    drop(report);
                    let scanned = outcome.scanned;
                    let total = outcome.total;
                    let cancelled = outcome.cancelled;
                    let mut core = match state.0.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    let summary = core.finish_background_scan(&request, outcome);
                    eprintln!(
                        "[scan] 초기 스캔 {}: {scanned}/{total}곡 (+{} -{} ~{})",
                        if cancelled { "취소" } else { "완료" },
                        summary.added,
                        summary.removed,
                        summary.updated
                    );
                });
            if let Err(error) = spawned_scan {
                // Never leave the core stuck in `scanning`: fall back to a
                // synchronous scan on the (rare) thread-spawn failure.
                eprintln!("[scan] 백그라운드 스캔 시작 실패, 동기 스캔으로 전환: {error}");
                let request = {
                    let state = app.state::<CoreState>();
                    let mut core = match state.0.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    core.begin_scan()
                };
                let mut report = |scanned: usize, total: usize| {
                    let state = app.state::<CoreState>();
                    let mut core = match state.0.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    core.set_scan_progress(scanned, total);
                };
                let outcome =
                    app_core::run_background_scan(request.clone(), &scan_cancel, &mut report);
                let state = app.state::<CoreState>();
                let mut core = match state.0.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                core.finish_background_scan(&request, outcome);
            }

            // Thin host loop (~30 Hz): drives the core, forwards state changes,
            // position anchors (~10 Hz) and spectrum frames while playing, and
            // keeps the OS media overlay in sync.
            let handle = app.handle().clone();
            std::thread::Builder::new()
                .name("momsory-events".into())
                .spawn(move || {
                    let watcher = folder_watcher;
                    let mut watch_key = initial_watch_key;
                    let mut tick_counter: u32 = 0;
                    let mut last_smtc_sync = std::time::Instant::now();
                    loop {
                        std::thread::sleep(Duration::from_millis(33));
                        let Some(state) = handle.try_state::<CoreState>() else {
                            break;
                        };
                        let tick: TickResult = {
                            let mut core = match state.0.lock() {
                                Ok(guard) => guard,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            core.tick()
                        };

                        let state_changed = tick.state.is_some();
                        let position_ms = tick
                            .position
                            .as_ref()
                            .map(|position| position.position_ms)
                            .unwrap_or(0);
                        if let Some(player_state) = tick.state.as_ref() {
                            let key = (
                                player_state.watch_folders,
                                player_state.sources.clone(),
                            );
                            if watch_key != key {
                                eprintln!(
                                    "[watch] 감시 대상 갱신: enabled={} sources={}",
                                    key.0,
                                    key.1.len()
                                );
                                watcher.sync(if key.0 { key.1.clone() } else { Vec::new() });
                                watch_key = key;
                            }
                            let _ = handle.emit("player:state", player_state);
                            if has_smtc {
                                smtc_apply(
                                    &handle,
                                    smtc::SmtcUpdate::from_state(player_state, position_ms),
                                );
                                last_smtc_sync = std::time::Instant::now();
                            }
                        } else if has_smtc
                            && last_smtc_sync.elapsed() >= Duration::from_secs(1)
                        {
                            if let Some(position) = tick.position.as_ref() {
                                smtc_refresh(&handle, position.position_ms);
                                last_smtc_sync = std::time::Instant::now();
                            }
                        }
                        if let Some(position) = tick.position {
                            if state_changed || tick_counter % 3 == 0 {
                                let _ = handle.emit("player:position", position);
                            }
                        }
                        tick_counter = tick_counter.wrapping_add(1);
                        if let Some(spectrum) = tick.spectrum {
                            let _ = handle.emit("player:spectrum", spectrum);
                        }
                        if let Some(levels) = tick.levels {
                            let _ = handle.emit("player:levels", levels);
                        }
                    }
                })
                .ok();

            // Tray icon exists only when "종료 시 트레이" is enabled (default on).
            sync_tray(app.handle(), close_to_tray);

            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the main window keeps the player alive in the system tray
            // when the "종료 시 트레이" option is on; when off it exits
            // completely. Other windows (e.g. the Skin Maker) close normally.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() != "main" {
                    return;
                }
                let app = window.app_handle();
                let close_to_tray = app
                    .try_state::<CoreState>()
                    .map(|state| match state.0.lock() {
                        Ok(core) => core.close_to_tray(),
                        Err(poisoned) => poisoned.into_inner().close_to_tray(),
                    })
                    .unwrap_or(true);
                api.prevent_close();
                if close_to_tray {
                    let _ = window.hide();
                } else {
                    exit_app(app);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            add_paths,
            add_library_paths,
            add_playlist_paths,
            add_library_paths_to_playlist,
            play_library_path,
            read_cover,
            read_cover_thumb,
            play_index,
            toggle_pause,
            next_track,
            prev_track,
            stop,
            seek,
            set_volume,
            set_repeat_mode,
            set_shuffle,
            set_eq_enabled,
            set_eq_gains,
            set_playlist_view,
            set_library_view,
            set_layout,
            open_skin_editor_window,
            set_library_width,
            set_library_hidden,
            set_playlist_hidden,
            set_library_folder_order,
            set_appearance,
            set_close_to_tray,
            set_track_color,
            set_confirm_delete,
            set_delete_to_trash,
            set_portable_storage,
            delete_track,
            delete_folder,
            delete_library_track,
            delete_library_folder,
            remove_source,
            remove_all_sources,
            set_spectrum_active,
            clear_error,
            move_track,
            move_folder,
            reveal_in_explorer,
            sort_queue,
            search_tracks,
            save_smart_playlist,
            delete_smart_playlist,
            export_m3u,
            import_m3u,
            sync_m3u_paths,
            get_skin_bundle,
            set_skin,
            get_skin_bundle_for,
            save_skin,
            delete_skin,
            set_plugin_enabled,
            set_plugin_param,
            get_visualizer_script,
            find_cover_for_track,
            get_vumeter_skins,
            set_vumeter_skin,
            set_replay_gain_mode,
            quit_app,
            set_watch_folders,
            get_autostart,
            set_autostart,
            updater::app_version,
            updater::check_update,
            updater::install_update,
            cancel_scan,
            save_custom_template,
            delete_custom_template
        ])
        .run(tauri::generate_context!())
        .expect("error while running momsory");
}
