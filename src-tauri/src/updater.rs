//! Auto-updater commands.
//!
//! The Tauri updater plugin verifies a minisign signature (public key baked
//! into `tauri.conf.json` under `plugins.updater.pubkey`) over the downloaded
//! release artifact. Endpoints default to the manifest URL configured in
//! `plugins.updater.endpoints`; `MOMSORY_UPDATER_ENDPOINT` (comma-separated
//! URLs) overrides them at runtime for local testing or an internal mirror.
//!
//! Commands:
//! - `app_version` -> current version string
//! - `check_update` -> `None` when up to date, otherwise release info
//! - `install_update` -> downloads, verifies and launches the installer,
//!   emitting `updater:progress` events (`downloading` / `installing`)

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Environment variable overriding the update manifest endpoints
/// (comma-separated list of http/https URLs).
const ENDPOINT_ENV: &str = "MOMSORY_UPDATER_ENDPOINT";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub version: String,
    pub notes: Option<String>,
    /// Publish timestamp (Unix seconds), when the manifest provides one.
    pub date: Option<i64>,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    /// `downloading` or `installing`.
    pub phase: &'static str,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    let updater = build_updater(&app)?;
    let update = updater.check().await.map_err(|error| friendly_error(&error))?;
    Ok(update.as_ref().map(update_info))
}

/// Checks again for an update and, when present, downloads and verifies it,
/// then hands off to the platform installer. On Windows the updater launches
/// the NSIS installer and exits this process; the installer restarts the new
/// version. Progress is reported through `updater:progress` events.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let updater = build_updater(&app)?;
    let Some(update) = updater.check().await.map_err(|error| friendly_error(&error))? else {
        return Err("설치할 업데이트가 없습니다. 이미 최신 버전입니다.".to_string());
    };

    let chunk_handle = app.clone();
    let finish_handle = app.clone();
    let _ = app.emit(
        "updater:progress",
        UpdateProgress {
            phase: "downloading",
            downloaded: 0,
            total: None,
        },
    );
    let mut downloaded: u64 = 0;
    let mut total: Option<u64> = None;
    update
        .download_and_install(
            move |chunk_length, content_length| {
                downloaded += chunk_length as u64;
                if content_length.is_some() {
                    total = content_length;
                }
                let _ = chunk_handle.emit(
                    "updater:progress",
                    UpdateProgress {
                        phase: "downloading",
                        downloaded,
                        total,
                    },
                );
            },
            move || {
                let _ = finish_handle.emit(
                    "updater:progress",
                    UpdateProgress {
                        phase: "installing",
                        downloaded: 0,
                        total: None,
                    },
                );
            },
        )
        .await
        .map_err(|error| friendly_error(&error))?;

    // Windows exits inside `download_and_install` after launching the
    // installer, so reaching this point means the platform defers the restart
    // to the caller; the frontend then asks the user to restart manually.
    Ok(())
}

fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let mut builder = app.updater_builder();
    if let Ok(raw) = std::env::var(ENDPOINT_ENV) {
        let mut endpoints = Vec::new();
        for part in raw.split(',').map(str::trim).filter(|part| !part.is_empty()) {
            let url = tauri::Url::parse(part)
                .map_err(|error| format!("업데이트 주소가 올바르지 않습니다: {part} ({error})"))?;
            endpoints.push(url);
        }
        if !endpoints.is_empty() {
            builder = builder
                .endpoints(endpoints)
                .map_err(|error| format!("업데이트 주소를 사용할 수 없습니다: {error}"))?;
        }
    }
    builder.build().map_err(|error| friendly_error(&error))
}

fn update_info(update: &Update) -> UpdateInfo {
    UpdateInfo {
        current_version: update.current_version.clone(),
        version: update.version.clone(),
        notes: update
            .body
            .clone()
            .filter(|body| !body.trim().is_empty()),
        date: update.date.map(|date| date.unix_timestamp()),
        target: update.target.clone(),
    }
}

fn friendly_error(error: &tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as UpdaterError;
    match error {
        UpdaterError::EmptyEndpoints => "업데이트 배포 주소가 설정되지 않았습니다.".to_string(),
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) => format!(
            "업데이트 서버에 연결할 수 없습니다. 네트워크와 배포 주소를 확인하세요. ({error})"
        ),
        UpdaterError::ReleaseNotFound => {
            "업데이트 서버에서 릴리스 정보를 찾을 수 없습니다. 배포 주소를 확인하세요.".to_string()
        }
        UpdaterError::Minisign(_) => {
            "업데이트 파일의 서명이 올바르지 않아 설치를 중단했습니다.".to_string()
        }
        _ => format!("업데이트 처리 중 오류가 발생했습니다: {error}"),
    }
}
