//! momsory GPUI prototype entry point.
//!
//! Usage:
//!   momsory-gpui [music-folder-or-file]...
//!   MOMSORY_GPUI_MUSIC="C:\Music;D:\Samples" momsory-gpui
//!   MOMSORY_GPUI_CONFIG="C:\temp\settings.json" momsory-gpui
//!
//! The prototype keeps its settings in `%LOCALAPPDATA%\momsory-gpui\settings.json`
//! so it never touches the real Tauri app's `%APPDATA%\com.momsory.desktop` data.

mod palette;
mod skin_render;
mod ui;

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

    let config_path = env::var_os("MOMSORY_GPUI_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let base = env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(env::temp_dir);
            base.join("momsory-gpui").join("settings.json")
        });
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
    let mut core = match AppCore::new(Some(config_path.clone())) {
        Ok(core) => core,
        Err(error) => {
            eprintln!("momsory-gpui: 오디오/설정 초기화 실패: {error}");
            std::process::exit(1);
        }
    };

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
    if !music_paths.is_empty() {
        if let Err(error) = core.add_paths(&music_paths) {
            eprintln!("momsory-gpui: 음악 경로 추가 실패: {error}");
        }
    }

    ui::run(core, settings_root);
}
