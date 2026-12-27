//! Prototype update checker.
//!
//! Reads the same static updater manifest the Tauri build embeds
//! (`plugins.updater.endpoints` in `src-tauri/tauri.conf.json`):
//! `https://github.com/zagk/momsory/releases/latest/download/latest.json`
//! (override with `MOMSORY_UPDATER_ENDPOINT`, a comma-separated list of
//! http/https URLs like the Tauri plugin).
//!
//! Manifest schema (Tauri static JSON):
//! ```json
//! {
//!   "version": "0.1.5",
//!   "notes": "…",
//!   "pub_date": "2026-12-27T00:00:00Z",
//!   "platforms": {
//!     "windows-x86_64": { "signature": "…", "url": "https://…/momsory_0.1.5_x64-setup.exe" }
//!   }
//! }
//! ```
//!
//! The checker downloads the manifest (WinHTTP, 128 KiB cap), compares the
//! manifest version with this build's version numerically, and reports the
//! release notes + installer URL. The Options "업데이트" section offers to open
//! the installer URL in the default browser (`ShellExecuteW`); downloading and
//! minisign-verifying the installer inside the GPUI prototype is not
//! implemented yet — the Tauri app keeps its full updater flow.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::remote_themes::http_get;

/// Environment variable overriding the manifest endpoints (comma-separated).
pub const ENDPOINT_ENV: &str = "MOMSORY_UPDATER_ENDPOINT";
/// Default manifest URL (same as `src-tauri/tauri.conf.json`).
pub const DEFAULT_ENDPOINT: &str =
    "https://github.com/zagk/momsory/releases/latest/download/latest.json";
/// Version of this GPUI prototype build.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Maximum manifest size accepted (128 KiB).
pub const MAX_MANIFEST_BYTES: usize = 128 * 1024;

/// Static Tauri updater manifest.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateManifest {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub platforms: BTreeMap<String, UpdatePlatform>,
}

/// One platform entry of the manifest.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdatePlatform {
    pub signature: String,
    pub url: String,
}

/// Information shown in the update dialog when a newer release exists.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    /// Installer URL from the manifest (http/https).
    pub url: String,
}

/// Platform key used in the Tauri updater manifest.
pub fn platform_key() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "windows-aarch64"
    } else {
        "windows-x86_64"
    }
}

/// Returns the first non-empty URL of `MOMSORY_UPDATER_ENDPOINT`, or
/// [`DEFAULT_ENDPOINT`].
pub fn resolve_endpoint() -> String {
    std::env::var(ENDPOINT_ENV)
        .ok()
        .and_then(|value| {
            value
                .split(',')
                .map(str::trim)
                .find(|part| !part.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string())
}

/// Parses `major.minor.patch` (leading `v`/`V`, trailing `-pre`/`+build`
/// ignored) into numeric components. Non-numeric components become 0.
pub fn version_components(version: &str) -> Vec<u64> {
    let trimmed = version.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or("").trim();
    let mut parts: Vec<u64> = core
        .split('.')
        .map(|part| part.trim().parse::<u64>().unwrap_or(0))
        .collect();
    while parts.last() == Some(&0) {
        parts.pop();
    }
    parts
}

/// Numeric comparison of two version strings (`1.2.10` > `1.2.9`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let left = version_components(a);
    let right = version_components(b);
    let len = left.len().max(right.len());
    for index in 0..len {
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        match l.cmp(&r) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

fn valid_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !value.chars().any(char::is_whitespace)
}

/// Parses and validates a manifest JSON string.
pub fn parse_manifest(raw: &str) -> Result<UpdateManifest, String> {
    let mut manifest: UpdateManifest = serde_json::from_str(raw)
        .map_err(|error| format!("업데이트 매니페스트 파싱 실패: {error}"))?;
    manifest.version = manifest
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if manifest.version.is_empty() || version_components(&manifest.version).is_empty() {
        return Err("업데이트 매니페스트에 올바른 version이 없습니다".to_string());
    }
    manifest.notes = manifest.notes.trim().to_string();
    manifest.pub_date = manifest.pub_date.trim().to_string();
    for (platform, entry) in manifest.platforms.iter_mut() {
        entry.url = entry.url.trim().to_string();
        entry.signature = entry.signature.trim().to_string();
        if !entry.url.is_empty() && !valid_http_url(&entry.url) {
            return Err(format!(
                "업데이트 매니페스트의 {platform} 설치 파일 URL이 http(s)가 아닙니다"
            ));
        }
    }
    Ok(manifest)
}

/// Compares a fetched manifest with this build and returns the update info
/// when a newer version exists.
pub fn evaluate_manifest(
    manifest: &UpdateManifest,
    target: &str,
) -> Result<Option<UpdateInfo>, String> {
    let Some(platform) = manifest.platforms.get(target) else {
        return Err(format!(
            "업데이트 매니페스트에 이 플랫폼({target}) 항목이 없습니다"
        ));
    };
    if !valid_http_url(&platform.url) {
        return Err(format!(
            "업데이트 매니페스트의 {target} 설치 파일 URL이 올바르지 않습니다"
        ));
    }
    if compare_versions(&manifest.version, CURRENT_VERSION) != Ordering::Greater {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        version: manifest.version.clone(),
        notes: manifest.notes.clone(),
        pub_date: manifest.pub_date.clone(),
        url: platform.url.clone(),
    }))
}

/// Downloads `endpoint` (WinHTTP) and evaluates it against this build.
pub fn check_update_from(endpoint: &str, target: &str) -> Result<Option<UpdateInfo>, String> {
    let bytes = http_get(endpoint, MAX_MANIFEST_BYTES)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "업데이트 매니페스트가 UTF-8 텍스트가 아닙니다".to_string())?;
    let manifest = parse_manifest(&text)?;
    evaluate_manifest(&manifest, target)
}

/// Opens an `http(s)` URL in the user's default browser (`ShellExecuteW`).
pub fn open_url(url: &str) -> bool {
    if !valid_http_url(url) {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let verb: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        result as isize > 32
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CURRENT_VERSION, DEFAULT_ENDPOINT, ENDPOINT_ENV, compare_versions, evaluate_manifest,
        parse_manifest, platform_key, resolve_endpoint, version_components,
    };
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn version_comparison_is_numeric() {
        assert_eq!(
            compare_versions("0.1.5", "0.1.4"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("0.1.10", "0.1.9"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("0.2.0", "0.1.99"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(compare_versions("v1.0.0", "1.0"), std::cmp::Ordering::Equal);
        assert_eq!(
            compare_versions("1.0.0", "1.0.0"),
            std::cmp::Ordering::Equal
        );
        assert_eq!(compare_versions("0.1.3", "0.1.4"), std::cmp::Ordering::Less);
        assert_eq!(
            compare_versions("1.0.0-beta", "1.0.0"),
            std::cmp::Ordering::Equal
        );
        assert_eq!(version_components("v0.1.0"), vec![0, 1]);
        assert_eq!(version_components("2.3.4"), vec![2, 3, 4]);
    }

    #[test]
    fn manifest_parsing_follows_the_tauri_static_format() {
        let raw = r#"{
            "version": "9.9.9",
            "notes": "  Big release  ",
            "pub_date": "2026-12-27T00:00:00Z",
            "platforms": {
                "windows-x86_64": { "signature": "sig", "url": " https://example.test/momsory-setup.exe " },
                "windows-aarch64": { "signature": "sig2", "url": "https://example.test/momsory-arm.exe" }
            }
        }"#;
        let manifest = parse_manifest(raw).expect("manifest parses");
        assert_eq!(manifest.version, "9.9.9");
        assert_eq!(manifest.notes, "Big release");
        assert_eq!(
            manifest.platforms["windows-x86_64"].url,
            "https://example.test/momsory-setup.exe"
        );
        let info = evaluate_manifest(&manifest, "windows-x86_64")
            .expect("evaluates")
            .expect("newer version");
        assert_eq!(info.current_version, CURRENT_VERSION);
        assert_eq!(info.version, "9.9.9");
        assert_eq!(info.url, "https://example.test/momsory-setup.exe");

        // Same or older versions mean "up to date".
        let same = raw.replace("9.9.9", CURRENT_VERSION);
        assert!(
            evaluate_manifest(&parse_manifest(&same).unwrap(), "windows-x86_64")
                .unwrap()
                .is_none()
        );
        let older = raw.replace("9.9.9", "0.0.1");
        assert!(
            evaluate_manifest(&parse_manifest(&older).unwrap(), "windows-x86_64")
                .unwrap()
                .is_none()
        );

        // Unknown platform / non-http installer URL / bad JSON are errors.
        assert!(evaluate_manifest(&manifest, "linux-x86_64").is_err());
        assert!(
            parse_manifest(&raw.replace("https://example.test/momsory-setup.exe", "file:///x.exe"))
                .is_err()
        );
        assert!(parse_manifest("not json").is_err());
        assert!(parse_manifest(r#"{"version":" "}"#).is_err());
        assert_eq!(
            platform_key(),
            if cfg!(target_arch = "aarch64") {
                "windows-aarch64"
            } else {
                "windows-x86_64"
            }
        );
        assert!(DEFAULT_ENDPOINT.ends_with("/latest.json"));
    }

    #[test]
    fn endpoint_override_reads_first_non_empty_entry() {
        let previous = std::env::var(ENDPOINT_ENV).ok();
        unsafe {
            std::env::remove_var(ENDPOINT_ENV);
            assert_eq!(resolve_endpoint(), DEFAULT_ENDPOINT);
            std::env::set_var(
                ENDPOINT_ENV,
                " , http://127.0.0.1:9/a.json , http://127.0.0.1:9/b.json",
            );
            assert_eq!(resolve_endpoint(), "http://127.0.0.1:9/a.json");
            if let Some(previous) = previous {
                std::env::set_var(ENDPOINT_ENV, previous);
            }
        }
    }

    #[test]
    fn check_update_downloads_and_evaluates_a_manifest() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let body_new = format!(
            r#"{{"version":"99.0.0","notes":"fixes","pub_date":"2026-12-27","platforms":{{"windows-x86_64":{{"signature":"s","url":"https://example.test/setup.exe"}}}}}}"#
        );
        let body_same = format!(
            r#"{{"version":"{CURRENT_VERSION}","platforms":{{"windows-x86_64":{{"signature":"s","url":"https://example.test/setup.exe"}}}}}}"#
        );
        let calls_thread = calls.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
                let mut buffer = [0u8; 2048];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let index = calls_thread.fetch_add(1, Ordering::SeqCst);
                let (status, body) = match path {
                    "/new.json" => ("200 OK", body_new.clone()),
                    "/same.json" => ("200 OK", body_same.clone()),
                    "/bad.json" => ("200 OK", "{\"version\":\"\"}".to_string()),
                    _ => ("404 Not Found", "missing".to_string()),
                };
                let _ = index;
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        let target = platform_key();
        let base = format!("http://{addr}");
        let info = super::check_update_from(&format!("{base}/new.json"), target)
            .expect("check ok")
            .expect("update available");
        assert_eq!(info.version, "99.0.0");
        assert_eq!(info.notes, "fixes");
        assert_eq!(info.url, "https://example.test/setup.exe");
        assert!(
            super::check_update_from(&format!("{base}/same.json"), target)
                .expect("check ok")
                .is_none()
        );
        let error = super::check_update_from(&format!("{base}/bad.json"), target).unwrap_err();
        assert!(error.contains("version"), "unexpected error: {error}");
        let error = super::check_update_from(&format!("{base}/missing.json"), target).unwrap_err();
        assert!(error.contains("404"), "unexpected error: {error}");
        assert!(super::check_update_from("ftp://example.test/latest.json", target).is_err());
        assert!(!super::open_url("file:///C:/Windows/System32/cmd.exe"));
        let _ = calls;
    }
}
