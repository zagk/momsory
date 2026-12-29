//! momsory GPUI prototype entry point.
//!
//! Usage:
//!   momsory-gpui [music-folder-or-file]...
//!   MOMSORY_GPUI_MUSIC="C:\Music;D:\Samples" momsory-gpui
//!   MOMSORY_GPUI_CONFIG="C:\temp\settings.json" momsory-gpui
//!
//! The prototype keeps its settings in `%LOCALAPPDATA%\momsory-gpui\settings.json`
//! (or next to the executable when portable storage is on) so it never touches
//! the real Tauri app's `%APPDATA%\com.momsory.desktop` data.

#![recursion_limit = "512"]

mod autostart;
mod file_dialog;
mod font_bundles;
mod palette;
mod plugin_page;
mod remote_plugins;
mod remote_themes;
mod scan;
mod single_instance;
mod skin_render;
mod smtc;
mod tray;
mod ui;
mod updater;
mod visualizer;
mod vu_analog;
mod watcher;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use app_core::AppCore;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("momsory-gpui — native GPUI prototype");
        println!("usage: momsory-gpui [music-folder-or-file]...");
        println!("env: MOMSORY_GPUI_CONFIG=<settings path>, MOMSORY_GPUI_MUSIC=<path;path>");
        return;
    }

    let app_data_dir = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("momsory-gpui");
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));

    // Resolution order: explicit MOMSORY_GPUI_CONFIG (tests/fixtures), then a
    // `settings.json` next to the executable (portable storage), then the
    // per-user app-data folder. Skins stay in the app-data folder either way.
    let (config_path, default_dir, portable) =
        if let Some(explicit) = env::var_os("MOMSORY_GPUI_CONFIG").map(PathBuf::from) {
            let parent = explicit
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| app_data_dir.clone());
            (explicit, parent, false)
        } else if let Some(exe_dir) = exe_dir
            .as_ref()
            .filter(|dir| dir.join("settings.json").is_file())
        {
            (exe_dir.join("settings.json"), app_data_dir.clone(), true)
        } else {
            (
                app_data_dir.join("settings.json"),
                app_data_dir.clone(),
                false,
            )
        };
    if let Some(parent) = config_path.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            eprintln!(
                "momsory-gpui: 설정 폴더를 만들 수 없습니다 ({}): {error}",
                parent.display()
            );
            std::process::exit(1);
        }
    }

    let settings_root = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    // One running instance per config/storage folder. A second launch asks the
    // first instance (via `gpui-instance.lock`) to show/restore its window and
    // exits before touching the audio engine or the library index.
    let instance_path = settings_root.join("gpui-instance.lock");
    let instance_guard = single_instance::SingleInstanceGuard::acquire(&instance_path);
    if instance_guard.already_running() {
        let activated = single_instance::focus_existing(&instance_path);
        eprintln!(
            "momsory-gpui: 이미 실행 중인 인스턴스가 있습니다{}",
            if activated {
                " — 기존 창을 활성화했습니다"
            } else {
                ""
            }
        );
        return;
    }
    let start_hidden = args.iter().any(|arg| arg == "--hidden");
    let mut music_paths: Vec<String> = args
        .into_iter()
        .filter(|arg| !arg.starts_with("--"))
        .collect();
    if let Ok(extra) = env::var("MOMSORY_GPUI_MUSIC") {
        for path in extra
            .split(';')
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            music_paths.push(path.to_string());
        }
    }
    // Without explicit CLI/env paths the initial library scan runs on a
    // background thread (window appears immediately, progress banner +
    // `스캔 취소`); explicit startup paths keep the synchronous add so they are
    // in the library before the first frame.
    let core_result = if music_paths.is_empty() {
        AppCore::new_deferred_with_storage(
            Some(config_path.clone()),
            Some(default_dir.clone()),
            portable,
        )
    } else {
        AppCore::new_with_storage(
            Some(config_path.clone()),
            Some(default_dir.clone()),
            portable,
        )
    };
    let mut core = match core_result {
        Ok(core) => core,
        Err(error) => {
            eprintln!("momsory-gpui: 미디어 설정 초기화 실패: {error}");
            std::process::exit(1);
        }
    };
    if !music_paths.is_empty() {
        if let Err(error) = core.add_paths(&music_paths) {
            eprintln!("momsory-gpui: 음악 경로 추가 실패: {error}");
        }
    }

    ui::run(
        core,
        settings_root,
        default_dir,
        start_hidden,
        instance_guard,
    );
}
