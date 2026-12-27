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
//! release notes + installer URL + minisign signature. The installer can then
//! be streamed to `<temp>/momsory-gpui-update/v<version>/` with progress and
//! verified against the embedded Tauri minisign public key (or
//! `MOMSORY_UPDATER_PUBKEY` for local testing) before it is moved into place;
//! a verified installer is launched detached with `/P /UPDATE` (NSIS passive
//! update, mirroring tauri-plugin-updater) and the app exits. The signature's
//! trusted comment is also checked for Tauri's `version:` field and must match
//! the manifest version when present (`MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION`
//! turns a missing field into an error, like `require_signed_version`).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

use crate::remote_themes::http_get;

/// Environment variable overriding the manifest endpoints (comma-separated).
pub const ENDPOINT_ENV: &str = "MOMSORY_UPDATER_ENDPOINT";
/// Environment variable overriding the minisign public key (base64 of the
/// `.pub` file, same format as the Tauri config value). Mainly for tests.
pub const PUBKEY_ENV: &str = "MOMSORY_UPDATER_PUBKEY";
/// Environment variable mirroring Tauri's `require_signed_version` updater
/// option (`1`/`true` rejects signatures whose trusted comment carries no
/// `version:` field).
pub const REQUIRE_SIGNED_VERSION_ENV: &str = "MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION";
/// Default manifest URL (same as `src-tauri/tauri.conf.json`).
pub const DEFAULT_ENDPOINT: &str =
    "https://github.com/zagk/momsory/releases/latest/download/latest.json";
/// Tauri updater minisign public key (`plugins.updater.pubkey` in
/// `src-tauri/tauri.conf.json`, base64 of the `.pub` file).
pub const DEFAULT_PUBKEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEJCMUIzQ0U5Njk3QUVENUEKUldSYTdYcHA2VHdidTVidWowMmNFc3BIZXRkL2pFd2QyRndLMGhSaVYwd21DeVlPeHdWWldtWk4K";
/// Version of this GPUI prototype build.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Maximum manifest size accepted (128 KiB).
pub const MAX_MANIFEST_BYTES: usize = 128 * 1024;
/// Maximum installer size accepted (256 MiB).
pub const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
/// Sub-folder of the system temp directory where verified installers are kept.
pub const INSTALLER_DIR: &str = "momsory-gpui-update";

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
    /// Minisign signature from the manifest (base64 of the `.sig` file text).
    pub signature: String,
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
        signature: platform.signature.clone(),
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

/// Minisign public key from `MOMSORY_UPDATER_PUBKEY` or the Tauri default.
pub fn configured_public_key() -> String {
    std::env::var(PUBKEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PUBKEY_B64.to_string())
}

/// Decodes a base64-wrapped text value (Tauri's updater config stores both the
/// public key and each manifest `signature` as base64 of the minisign text).
fn decode_base64_text(encoded: &str) -> Result<String, String> {
    let cleaned: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|error| format!("base64 디코딩 실패: {error}"))?;
    String::from_utf8(bytes).map_err(|_| "base64 내용이 UTF-8 텍스트가 아닙니다".to_string())
}

/// Whether signatures without a `version:` trusted-comment field are rejected
/// (`MOMSORY_UPDATER_REQUIRE_SIGNED_VERSION=1|true|yes`), mirroring Tauri's
/// `require_signed_version` option (default off for older signatures).
pub fn require_signed_version() -> bool {
    std::env::var(REQUIRE_SIGNED_VERSION_ENV)
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

/// Reads the `version` field out of a signature's trusted comment, which the
/// Tauri CLI writes as tab-separated `key:value` pairs, e.g.
/// `timestamp:1700000000\tfile:app.exe\tversion:1.2.3`.
pub fn signed_version(trusted_comment: &str) -> Option<&str> {
    trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn normalized_version(version: &str) -> &str {
    version.trim().trim_start_matches(['v', 'V'])
}

/// Mirrors `verify_signed_version` from tauri-plugin-updater: when the
/// signature's trusted comment records a version it must equal the announced
/// manifest version (leading `v` ignored); older signatures without one are
/// accepted unless `require_signed_version` is set.
pub fn verify_signed_version(
    trusted_comment: &str,
    announced_version: &str,
    require_signed_version: bool,
) -> Result<(), String> {
    let Some(signed) = signed_version(trusted_comment) else {
        return if require_signed_version {
            Err("업데이트 서명에 버전 정보(version:)가 없습니다".to_string())
        } else {
            Ok(())
        };
    };
    if normalized_version(signed) == normalized_version(announced_version) {
        Ok(())
    } else {
        Err(format!(
            "서명된 버전({signed})이 매니페스트 버전({announced_version})과 다릅니다"
        ))
    }
}

/// Verifies `data` against a base64-wrapped minisign `.sig` and `.pub`
/// (Ed25519 / pre-hashed, legacy signatures accepted like tauri-plugin-updater)
/// and returns the signature's trusted comment for version binding.
fn verify_minisign_signature(
    data: &[u8],
    release_signature_b64: &str,
    pubkey_b64: &str,
) -> Result<String, String> {
    let pub_text = decode_base64_text(pubkey_b64)?;
    let public_key = PublicKey::decode(&pub_text)
        .map_err(|error| format!("업데이트 공개 키 파싱 실패: {error}"))?;
    let signature_text = decode_base64_text(release_signature_b64)?;
    let signature = Signature::decode(&signature_text)
        .map_err(|error| format!("업데이트 서명 파싱 실패: {error}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|error| format!("업데이트 서명 검증 실패: {error}"))?;
    Ok(signature.trusted_comment().to_string())
}

/// Full updater verification: minisign signature, then signed-version binding
/// against `announced_version` (the manifest version).
pub fn verify_update_signature(
    data: &[u8],
    release_signature_b64: &str,
    pubkey_b64: &str,
    announced_version: &str,
    require_signed_version: bool,
) -> Result<(), String> {
    let trusted_comment = verify_minisign_signature(data, release_signature_b64, pubkey_b64)?;
    verify_signed_version(&trusted_comment, announced_version, require_signed_version)
}

fn sanitize_file_component(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Destination path for the verified installer of `info`:
/// `<temp>/momsory-gpui-update/v<version>/<installer file name>.exe`.
pub fn installer_path(info: &UpdateInfo) -> PathBuf {
    let without_query = info.url.split(['?', '#']).next().unwrap_or("");
    let file_name = without_query
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let safe = sanitize_file_component(file_name);
    let file_name = if safe.len() > 4 && safe.to_ascii_lowercase().ends_with(".exe") {
        safe
    } else {
        format!(
            "momsory-update-{}.exe",
            sanitize_file_component(&info.version)
        )
    };
    std::env::temp_dir()
        .join(INSTALLER_DIR)
        .join(format!("v{}", sanitize_file_component(&info.version)))
        .join(file_name)
}

/// NSIS installer arguments, mirroring the Tauri updater on Windows: `/P`
/// (passive progress bar) + `/UPDATE` so the installer updates an existing
/// installation instead of asking for a fresh install location.
pub fn installer_command(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(path);
    command.arg("/P").arg("/UPDATE");
    command
}

/// Starts the verified installer detached (does not wait for it) and returns
/// its process id. The caller is expected to exit the app afterwards.
pub fn launch_installer(path: &Path) -> Result<u32, String> {
    if !path.is_file() {
        return Err(format!("검증된 설치 파일이 없습니다: {}", path.display()));
    }
    let mut command = installer_command(path);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let child = command
        .spawn()
        .map_err(|error| format!("설치 파일을 실행하지 못했습니다: {error}"))?;
    Ok(child.id())
}

/// Downloads `url` to `dest` (via a `.part` file), verifies it against the
/// manifest's minisign signature and signed version (`announced_version`),
/// and only then moves it into place. Returns the verified installer size.
pub fn download_installer(
    url: &str,
    dest: &Path,
    signature_b64: &str,
    pubkey_b64: &str,
    announced_version: &str,
    require_signed_version: bool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, String> {
    if !valid_http_url(url) {
        return Err(format!("지원하지 않는 설치 파일 URL입니다: {url}"));
    }
    if signature_b64.trim().is_empty() {
        return Err("업데이트 매니페스트에 서명(signature)이 없습니다".to_string());
    }
    let Some(parent) = dest.parent() else {
        return Err("설치 파일 저장 폴더를 찾을 수 없습니다".to_string());
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("설치 파일 폴더를 만들 수 없습니다: {error}"))?;
    let (part, meta) = installer_part_paths(dest);
    // Resume only when the leftover `.part` belongs to the same URL.
    let offset = resumable_part_offset(&part, &meta, url);
    if offset == 0 {
        let _ = std::fs::remove_file(&part);
    }
    let _ = std::fs::write(&meta, serde_json::json!({ "url": url }).to_string());
    let downloaded =
        match resume_download_to_file(url, &part, offset, MAX_INSTALLER_BYTES, on_progress) {
            Ok(total) => total,
            Err((error, keep_part)) => {
                // Interrupted transfers keep `.part` + `.part.json` so the next
                // attempt can request `Range: bytes=<size>-`; protocol errors
                // (4xx/5xx, mismatched Content-Range, disk errors) discard them.
                if !keep_part {
                    let _ = std::fs::remove_file(&part);
                    let _ = std::fs::remove_file(&meta);
                }
                return Err(error);
            }
        };
    let bytes = match std::fs::read(&part) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(&meta);
            return Err(format!("내려받은 설치 파일을 읽을 수 없습니다: {error}"));
        }
    };
    if let Err(error) = verify_update_signature(
        &bytes,
        signature_b64,
        pubkey_b64,
        announced_version,
        require_signed_version,
    ) {
        // A resumed file that fails verification is discarded so the next
        // attempt starts from scratch instead of resuming corrupt bytes.
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&meta);
        return Err(error);
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&part, dest).map_err(|error| {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&meta);
        format!("검증된 설치 파일을 옮기지 못했습니다: {error}")
    })?;
    let _ = std::fs::remove_file(&meta);
    Ok(downloaded)
}

/// Paths of the in-progress installer download (`.<name>.part`) and its resume
/// marker (`.<name>.part.json`, which records the source URL).
pub fn installer_part_paths(dest: &Path) -> (PathBuf, PathBuf) {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("installer.exe");
    (
        parent.join(format!(".{file_name}.part")),
        parent.join(format!(".{file_name}.part.json")),
    )
}

/// Size of a resumable `.part` file (0 = start from the beginning): the file
/// must be non-empty, within the size cap, and its marker must name `url`.
fn resumable_part_offset(part: &Path, meta: &Path, url: &str) -> u64 {
    let Ok(text) = std::fs::read_to_string(meta) else {
        return 0;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return 0;
    };
    if value.get("url").and_then(|value| value.as_str()) != Some(url) {
        return 0;
    }
    match std::fs::metadata(part) {
        Ok(metadata)
            if metadata.is_file()
                && metadata.len() > 0
                && metadata.len() <= MAX_INSTALLER_BYTES =>
        {
            metadata.len()
        }
        _ => 0,
    }
}

/// Parses `Content-Range: bytes <start>-<end>/<total|*>` into `(start, total)`.
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let trimmed = value.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))?;
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        other => Some(other.parse::<u64>().ok()?),
    };
    Some((start, total))
}

/// Downloads into `dest` starting at `offset` (resuming a partial file):
/// sends `Range: bytes=<offset>-`, appends on `206 Partial Content` with a
/// matching `Content-Range`, restarts from zero on `200 OK`, and returns
/// `(cumulative_downloaded, total)` progress. Errors carry a `keep_part` flag:
/// true for interrupted transfers that can be resumed, false for protocol or
/// disk errors that must discard the partial file.
fn resume_download_to_file(
    url: &str,
    dest: &Path,
    offset: u64,
    max_bytes: u64,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, (String, bool)> {
    #[cfg(windows)]
    {
        winhttp_resume_download(url, dest, offset, max_bytes, on_progress)
    }
    #[cfg(not(windows))]
    {
        let _ = (url, dest, offset, max_bytes, on_progress);
        Err((
            "업데이트 다운로드는 Windows(WinHTTP)에서만 지원합니다".to_string(),
            false,
        ))
    }
}

#[cfg(windows)]
fn winhttp_resume_download(
    url: &str,
    dest: &Path,
    offset: u64,
    max_bytes: u64,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, (String, bool)> {
    use std::ffi::c_void;
    use std::io::Write;
    use windows_sys::Win32::Networking::WinHttp::{
        URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl,
        WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
        WinHttpSetTimeouts,
    };

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    let network_error = |message: String, keep: bool| -> (String, bool) { (message, keep) };
    let can_keep = offset > 0;
    if !valid_http_url(url) {
        return Err(network_error(
            format!("지원하지 않는 URL입니다: {url}"),
            false,
        ));
    }
    let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let mut parts: URL_COMPONENTS = unsafe { std::mem::zeroed() };
    parts.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
    parts.dwSchemeLength = u32::MAX;
    parts.dwHostNameLength = u32::MAX;
    parts.dwUrlPathLength = u32::MAX;
    parts.dwExtraInfoLength = u32::MAX;
    if unsafe { WinHttpCrackUrl(url_w.as_ptr(), 0, 0, &mut parts) } == 0 {
        return Err(network_error(
            format!("URL을 해석할 수 없습니다: {url}"),
            false,
        ));
    }
    let slice = |ptr: *const u16, len: u32| -> String {
        if ptr.is_null() || len == 0 || len == u32::MAX {
            String::new()
        } else {
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len as usize) })
        }
    };
    let scheme = slice(parts.lpszScheme, parts.dwSchemeLength);
    let host = slice(parts.lpszHostName, parts.dwHostNameLength);
    let mut path = slice(parts.lpszUrlPath, parts.dwUrlPathLength);
    path.push_str(&slice(parts.lpszExtraInfo, parts.dwExtraInfoLength));
    if path.is_empty() {
        path.push('/');
    }
    if host.is_empty() {
        return Err(network_error(
            format!("URL에 호스트가 없습니다: {url}"),
            false,
        ));
    }
    let secure = scheme.eq_ignore_ascii_case("https");
    let port = if parts.nPort != 0 {
        parts.nPort
    } else if secure {
        443
    } else {
        80
    };

    let agent: Vec<u16> = "momsory-gpui-updater/0.1\0".encode_utf16().collect();
    let mut session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if session.is_null() {
        session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
    }
    if session.is_null() {
        return Err(network_error(
            "WinHTTP 세션을 열 수 없습니다".to_string(),
            can_keep,
        ));
    }
    let session = Handle(session);
    let redirect_policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    unsafe {
        WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            &redirect_policy as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        WinHttpSetTimeouts(session.0, 5000, 10000, 10000, 30000);
    }

    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let connection = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    if connection.is_null() {
        return Err(network_error(
            format!("서버에 연결할 수 없습니다: {host}:{port}"),
            can_keep,
        ));
    }
    let connection = Handle(connection);

    let verb: Vec<u16> = "GET\0".encode_utf16().collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
    let request = unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        )
    };
    if request.is_null() {
        return Err(network_error(
            "WinHTTP 요청을 만들 수 없습니다".to_string(),
            can_keep,
        ));
    }
    let request = Handle(request);
    let range_header: Vec<u16> = if offset > 0 {
        format!("Range: bytes={offset}-\r\n")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    } else {
        Vec::new()
    };
    let sent = if offset > 0 {
        unsafe {
            WinHttpSendRequest(
                request.0,
                range_header.as_ptr(),
                u32::MAX,
                std::ptr::null(),
                0,
                0,
                0,
            )
        }
    } else {
        unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) }
    };
    if sent == 0 {
        return Err(network_error(
            format!("요청을 보내지 못했습니다: {url}"),
            can_keep,
        ));
    }
    if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(network_error(
            format!("응답을 받지 못했습니다: {url}"),
            can_keep,
        ));
    }

    let query_u32 = |header: u32| -> Option<u32> {
        let mut value: u32 = 0;
        let mut length = std::mem::size_of::<u32>() as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                header | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut value as *mut u32 as *mut c_void,
                &mut length,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(value)
    };
    let query_text = |header: u32| -> Option<String> {
        let mut length: u32 = 0;
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                header,
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut length,
                std::ptr::null_mut(),
            )
        };
        if length == 0 {
            return None;
        }
        let mut buffer = vec![0u16; (length as usize) / 2 + 2];
        let mut length2 = (buffer.len() * 2) as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.0,
                header,
                std::ptr::null(),
                buffer.as_mut_ptr() as *mut c_void,
                &mut length2,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        let units = ((length2 as usize) / 2).min(buffer.len());
        Some(
            String::from_utf16_lossy(&buffer[..units])
                .trim_end_matches('\0')
                .to_string(),
        )
    };
    let status = query_u32(WINHTTP_QUERY_STATUS_CODE)
        .ok_or_else(|| network_error(format!("HTTP 상태를 읽지 못했습니다: {url}"), can_keep))?;
    if status == 416 {
        return Err(network_error(
            format!(
                "서버가 이어받기를 거부했습니다 (HTTP 416): {url} — 다시 시도하면 처음부터 받습니다"
            ),
            false,
        ));
    }
    if status != 200 && status != 206 {
        return Err(network_error(format!("HTTP {status}: {url}"), can_keep));
    }

    // 206 must carry a matching Content-Range; 200 means the server ignored
    // the Range header (or this is a fresh download) and restarts from zero.
    let (start_offset, total) = if status == 206 {
        let Some(header) = query_text(WINHTTP_QUERY_CONTENT_RANGE) else {
            return Err(network_error(
                format!(
                    "Content-Range 헤더를 읽을 수 없습니다: {url} — 다시 시도하면 처음부터 받습니다"
                ),
                false,
            ));
        };
        let Some((start, total)) = parse_content_range(&header) else {
            return Err(network_error(
                format!(
                    "Content-Range 헤더 형식 오류: '{header}' — 다시 시도하면 처음부터 받습니다"
                ),
                false,
            ));
        };
        if start != offset {
            return Err(network_error(
                format!(
                    "서버가 요청한 재개 위치({offset})와 다른 위치({start})를 보냈습니다 — 다시 시도하면 처음부터 받습니다"
                ),
                false,
            ));
        }
        (start, total)
    } else {
        (
            0u64,
            query_u32(WINHTTP_QUERY_CONTENT_LENGTH)
                .map(|value| value as u64)
                .filter(|value| *value > 0),
        )
    };
    if let Some(total) = total {
        if total > max_bytes {
            return Err(network_error(
                format!("설치 파일이 너무 큽니다 ({total}바이트 > {max_bytes}바이트)"),
                false,
            ));
        }
        if start_offset > total {
            return Err(network_error(
                format!(
                    "재개 위치({start_offset})가 전체 크기({total})보다 큽니다 — 다시 시도하면 처음부터 받습니다"
                ),
                false,
            ));
        }
    }

    let file = if start_offset > 0 {
        std::fs::OpenOptions::new().append(true).open(dest)
    } else {
        std::fs::File::create(dest)
    }
    .map_err(|error| network_error(format!("설치 파일을 쓸 수 없습니다: {error}"), false))?;
    let mut writer = std::io::BufWriter::new(file);
    let mut downloaded: u64 = start_offset;
    on_progress(downloaded, total);
    loop {
        let mut available: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(request.0, &mut available) } == 0 {
            let _ = writer.flush();
            return Err(network_error(
                format!("다운로드가 중단되었습니다: {url} — 다시 시도하면 이어서 받습니다"),
                downloaded > 0,
            ));
        }
        if available == 0 {
            break;
        }
        let chunk_len = available.min(64 * 1024) as usize;
        let mut chunk = vec![0u8; chunk_len];
        let mut read: u32 = 0;
        if unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut c_void,
                chunk_len as u32,
                &mut read,
            )
        } == 0
        {
            let _ = writer.flush();
            return Err(network_error(
                format!("다운로드가 중단되었습니다: {url} — 다시 시도하면 이어서 받습니다"),
                downloaded > 0,
            ));
        }
        if read == 0 {
            break;
        }
        downloaded += read as u64;
        if downloaded > max_bytes {
            return Err(network_error(
                format!("설치 파일이 너무 큽니다 ({downloaded}바이트 > {max_bytes}바이트)"),
                false,
            ));
        }
        writer.write_all(&chunk[..read as usize]).map_err(|error| {
            network_error(format!("설치 파일을 쓰지 못했습니다: {error}"), false)
        })?;
        on_progress(downloaded, total);
    }
    writer.flush().map_err(|error| {
        network_error(format!("설치 파일을 저장하지 못했습니다: {error}"), false)
    })?;
    if let Some(total) = total {
        if downloaded < total {
            return Err(network_error(
                format!(
                    "다운로드가 중간에 끊겼습니다 ({downloaded}/{total} 바이트) — 다시 시도하면 이어서 받습니다"
                ),
                downloaded > 0,
            ));
        }
    }
    if downloaded == 0 {
        return Err(network_error(
            "빈 설치 파일을 받았습니다".to_string(),
            false,
        ));
    }
    Ok(downloaded)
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
    use base64::Engine as _;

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
        assert_eq!(info.signature, "s");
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

    /// Public minisign test vector shipped in the `minisign-verify` README
    /// (signs the bytes `b"test"`). Base64-wrapped like Tauri's config does.
    fn test_pubkey_and_signature() -> (String, String) {
        let pub_text = "untrusted comment: minisign public key: TEST\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\n";
        let sig_text = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==\n";
        let engine = base64::engine::general_purpose::STANDARD;
        (
            engine.encode(pub_text.as_bytes()),
            engine.encode(sig_text.as_bytes()),
        )
    }

    #[test]
    fn minisign_verification_accepts_valid_and_rejects_tampered() {
        let (pubkey, signature) = test_pubkey_and_signature();
        let verify = |data: &[u8], signature: &str, pubkey: &str| {
            super::verify_update_signature(data, signature, pubkey, "1.0.0", false)
        };
        assert!(verify(b"test", &signature, &pubkey).is_ok());
        let error = verify(b"test!", &signature, &pubkey).unwrap_err();
        assert!(error.contains("서명"), "unexpected error: {error}");
        let (other_pubkey, _) = {
            let pub_text = "untrusted comment: minisign public key: OTHER\nRWRa7Xpp6Twbu5buj02cEspHetd/jEwd2FwK0hRiV0wmCyYOxwVZWmZN\n";
            (
                base64::engine::general_purpose::STANDARD.encode(pub_text.as_bytes()),
                String::new(),
            )
        };
        assert!(verify(b"test", &signature, &other_pubkey).is_err());
        assert!(verify(b"test", "not-base64!!", &pubkey).is_err());
        assert!(verify(b"test", &signature, "not-base64!!").is_err());

        // The embedded Tauri public key from tauri.conf.json parses as a
        // valid minisign public key.
        let embedded = super::decode_base64_text(super::DEFAULT_PUBKEY_B64).expect("base64");
        assert!(embedded.starts_with("untrusted comment: minisign public key"));
        assert!(minisign_verify::PublicKey::decode(&embedded).is_ok());
    }

    #[test]
    fn signed_version_binding_mirrors_tauri_rules() {
        use super::{signed_version, verify_signed_version, verify_update_signature};
        let with_version = "timestamp:1700000000\tfile:app.exe\tversion:1.2.3";
        assert_eq!(signed_version(with_version), Some("1.2.3"));
        assert_eq!(signed_version("timestamp:1\tfile:a"), None);
        assert_eq!(signed_version("timestamp:1\tversion:  "), None);
        // Matching versions accept an optional leading v on either side.
        assert!(verify_signed_version(with_version, "1.2.3", true).is_ok());
        assert!(verify_signed_version(with_version, "v1.2.3", true).is_ok());
        assert!(verify_signed_version("version:v1.2.3", "1.2.3", true).is_ok());
        // Mismatch is always rejected, even when the field is optional.
        let mismatch = verify_signed_version(with_version, "1.2.4", false).unwrap_err();
        assert!(mismatch.contains("서명된 버전"), "{mismatch}");
        assert!(verify_signed_version(with_version, "1.2.4", true).is_err());
        // Missing field: allowed by default, rejected when required (Tauri option).
        assert!(verify_signed_version("timestamp:1\tfile:test", "1.0.0", false).is_ok());
        let missing = verify_signed_version("timestamp:1\tfile:test", "1.0.0", true).unwrap_err();
        assert!(missing.contains("버전 정보"), "{missing}");

        // The fixed minisign test vector carries no `version:` field, so its
        // signature is accepted in optional mode and rejected in strict mode.
        let (pubkey, signature) = test_pubkey_and_signature();
        assert!(verify_update_signature(b"test", &signature, &pubkey, "1.0.0", false).is_ok());
        let strict =
            verify_update_signature(b"test", &signature, &pubkey, "1.0.0", true).unwrap_err();
        assert!(strict.contains("버전 정보"), "{strict}");
        // Tampered data still fails before the version check.
        let tampered =
            verify_update_signature(b"test!", &signature, &pubkey, "1.0.0", false).unwrap_err();
        assert!(tampered.contains("서명"), "{tampered}");

        let previous = std::env::var(super::REQUIRE_SIGNED_VERSION_ENV).ok();
        unsafe {
            std::env::remove_var(super::REQUIRE_SIGNED_VERSION_ENV);
            assert!(!super::require_signed_version());
            std::env::set_var(super::REQUIRE_SIGNED_VERSION_ENV, " TRUE ");
            assert!(super::require_signed_version());
            std::env::set_var(super::REQUIRE_SIGNED_VERSION_ENV, "0");
            assert!(!super::require_signed_version());
            match previous {
                Some(previous) => std::env::set_var(super::REQUIRE_SIGNED_VERSION_ENV, previous),
                None => std::env::remove_var(super::REQUIRE_SIGNED_VERSION_ENV),
            }
        }
    }

    #[test]
    fn installer_path_and_command_mirror_tauri_defaults() {
        let info = super::UpdateInfo {
            current_version: CURRENT_VERSION.to_string(),
            version: "0.2.0".to_string(),
            notes: String::new(),
            pub_date: String::new(),
            url: "https://github.com/zagk/momsory/releases/download/v0.2.0/momsory_0.2.0_x64-setup.exe?download=1".to_string(),
            signature: String::new(),
        };
        let path = super::installer_path(&info);
        let text = path.to_string_lossy().replace('\\', "/");
        assert!(
            text.ends_with("momsory-gpui-update/v0.2.0/momsory_0.2.0_x64-setup.exe"),
            "{text}"
        );
        let command = super::installer_command(&path);
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();
        assert_eq!(args, vec!["/P".to_string(), "/UPDATE".to_string()]);
        assert_eq!(std::path::Path::new(command.get_program()), path.as_path());

        // Weird versions/file names are sanitized; missing .exe falls back.
        let odd = super::UpdateInfo {
            version: "1.0 beta/../x".to_string(),
            url: "https://example.test/download?id=7".to_string(),
            ..info.clone()
        };
        let odd_path = super::installer_path(&odd);
        let odd_text = odd_path.to_string_lossy().replace('\\', "/");
        assert!(
            odd_text.contains("/momsory-gpui-update/v1.0_beta_.._x/"),
            "{odd_text}"
        );
        assert!(
            odd_text.ends_with("/momsory-update-1.0_beta_.._x.exe"),
            "{odd_text}"
        );
        assert!(!odd_text.contains("..//"));
    }

    #[test]
    fn installer_download_streams_reports_progress_and_requires_valid_signature() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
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
                let (status, body): (&str, &[u8]) = match path {
                    "/setup.exe" => ("200 OK", b"test"),
                    "/tampered.exe" => ("200 OK", b"test!"),
                    "/big.exe" => ("200 OK", b"test-bigger"),
                    _ => ("404 Not Found", b"missing"),
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        let (pubkey, signature) = test_pubkey_and_signature();
        let dir = std::env::temp_dir().join(format!("momsory-updater-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("v9.9.9").join("momsory-setup.exe");
        let base = format!("http://{addr}");

        let mut progress: Vec<(u64, Option<u64>)> = Vec::new();
        let bytes = super::download_installer(
            &format!("{base}/setup.exe"),
            &dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |downloaded, total| progress.push((downloaded, total)),
        )
        .expect("valid signed installer downloads");
        assert_eq!(bytes, 4);
        assert_eq!(std::fs::read(&dest).unwrap(), b"test");
        assert_eq!(progress.first(), Some(&(0, Some(4))));
        assert_eq!(progress.last(), Some(&(4, Some(4))));
        // No .part file and no unverified leftovers remain.
        let leftovers: Vec<String> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty(), "part files left: {leftovers:?}");

        // Signature mismatch: rejected, nothing installed, .part cleaned up.
        let bad_dest = dir.join("v1.0.0").join("tampered.exe");
        let error = super::download_installer(
            &format!("{base}/tampered.exe"),
            &bad_dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains("서명"), "unexpected error: {error}");
        assert!(!bad_dest.exists());
        assert!(!bad_dest.with_file_name(".tampered.exe.part").exists());

        // Missing signature / HTTP 404 / oversized file are clean errors.
        let missing_sig_dest = dir.join("v1.0.0").join("nosig.exe");
        assert!(
            super::download_installer(
                &format!("{base}/setup.exe"),
                &missing_sig_dest,
                "",
                &pubkey,
                "9.9.9",
                false,
                &mut |_, _| {},
            )
            .err()
            .unwrap()
            .contains("서명")
        );
        assert!(
            super::download_installer(
                &format!("{base}/missing.exe"),
                &missing_sig_dest,
                &signature,
                &pubkey,
                "9.9.9",
                false,
                &mut |_, _| {},
            )
            .err()
            .unwrap()
            .contains("404")
        );
        let big_dest = dir.join("v1.0.0").join("big.exe");
        let error = super::download_installer(
            &format!("{base}/big.exe"),
            &big_dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(
            error.contains("서명") || error.contains("큽니다"),
            "unexpected error: {error}"
        );
        assert!(!big_dest.exists());

        // Streaming helper enforces the byte cap while downloading.
        let capped = dir.join("capped.bin");
        let (error, keep) = super::resume_download_to_file(
            &format!("{base}/setup.exe"),
            &capped,
            0,
            2,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains("너무 큽니다"), "unexpected error: {error}");
        assert!(!keep);
        assert!(!capped.exists());

        // Missing local file for launch is rejected without spawning anything.
        assert!(super::launch_installer(&dir.join("does-not-exist.exe")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn installer_download_resumes_from_part_file_with_range() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let mut resume_requests = 0usize;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
                let mut buffer = [0u8; 2048];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let range = request.lines().find_map(|line| {
                    line.strip_prefix("Range: bytes=")
                        .and_then(|value| value.trim().trim_end_matches('-').parse::<usize>().ok())
                });
                let full: &[u8] = b"test";
                match path {
                    "/resume.exe" => {
                        resume_requests += 1;
                        if resume_requests == 1 {
                            // First attempt: announce 4 bytes, send only "te", drop the socket.
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n",
                            );
                            let _ = stream.write_all(b"te");
                            let _ = stream.flush();
                        } else if let Some(start) = range {
                            let body = &full[start.min(full.len())..];
                            let header = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                full.len() - 1,
                                full.len(),
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(body);
                        } else {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                full.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(full);
                        }
                    }
                    "/ignore-range.exe" | "/other.exe" => {
                        // Ignores Range and always sends the full body with 200.
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            full.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(full);
                    }
                    _ => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
                let _ = stream.flush();
            }
        });
        let (pubkey, signature) = test_pubkey_and_signature();
        let dir = std::env::temp_dir().join(format!(
            "momsory-updater-resume-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("v9.9.9").join("resume.exe");
        let base = format!("http://{addr}");
        let url = format!("{base}/resume.exe");

        // First attempt is cut off after 2 bytes: error says it can resume and
        // the `.part` file + URL marker stay for the next attempt.
        let mut first_progress = Vec::new();
        let error = super::download_installer(
            &url,
            &dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |downloaded, total| first_progress.push((downloaded, total)),
        )
        .unwrap_err();
        assert!(
            error.contains("끊겼") || error.contains("중단"),
            "unexpected error: {error}"
        );
        assert!(!dest.exists());
        let (part, meta) = super::installer_part_paths(&dest);
        assert_eq!(std::fs::read(&part).unwrap(), b"te");
        assert!(meta.is_file());
        assert_eq!(first_progress.first(), Some(&(0, Some(4))));

        // Retry sends `Range: bytes=2-` → 206 appends "st", verifies signature.
        let mut second_progress = Vec::new();
        let bytes = super::download_installer(
            &url,
            &dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |downloaded, total| second_progress.push((downloaded, total)),
        )
        .expect("resumed download verifies");
        assert_eq!(bytes, 4);
        assert_eq!(std::fs::read(&dest).unwrap(), b"test");
        assert_eq!(second_progress.first(), Some(&(2, Some(4))));
        assert_eq!(second_progress.last(), Some(&(4, Some(4))));
        assert!(!part.exists(), ".part removed after install");
        assert!(!meta.exists(), ".part.json removed after install");

        // Same URL but server ignores Range (200 full body): restarts from zero.
        let ignore_dest = dir.join("v1.0.0").join("ignore.exe");
        let (ignore_part, ignore_meta) = super::installer_part_paths(&ignore_dest);
        std::fs::create_dir_all(ignore_dest.parent().unwrap()).unwrap();
        std::fs::write(&ignore_part, b"te").unwrap();
        std::fs::write(
            &ignore_meta,
            serde_json::json!({ "url": format!("{base}/ignore-range.exe") }).to_string(),
        )
        .unwrap();
        let mut ignore_progress = Vec::new();
        let bytes = super::download_installer(
            &format!("{base}/ignore-range.exe"),
            &ignore_dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |downloaded, total| ignore_progress.push((downloaded, total)),
        )
        .expect("200 fallback restarts cleanly");
        assert_eq!(bytes, 4);
        assert_eq!(ignore_progress.first(), Some(&(0, Some(4))));
        assert_eq!(std::fs::read(&ignore_dest).unwrap(), b"test");

        // Partial leftover from a different URL is never resumed.
        let other_dest = dir.join("v1.0.0").join("other.exe");
        let (other_part, other_meta) = super::installer_part_paths(&other_dest);
        std::fs::write(&other_part, b"xx").unwrap();
        std::fs::write(&other_meta, serde_json::json!({ "url": url }).to_string()).unwrap();
        let mut other_progress = Vec::new();
        let bytes = super::download_installer(
            &format!("{base}/other.exe"),
            &other_dest,
            &signature,
            &pubkey,
            "9.9.9",
            false,
            &mut |downloaded, total| other_progress.push((downloaded, total)),
        )
        .expect("fresh download for a new URL");
        assert_eq!(bytes, 4);
        assert_eq!(other_progress.first(), Some(&(0, Some(4))));
        assert_eq!(std::fs::read(&other_dest).unwrap(), b"test");

        // Content-Range parsing helper.
        assert_eq!(
            super::parse_content_range("bytes 2-3/4"),
            Some((2, Some(4)))
        );
        assert_eq!(super::parse_content_range("bytes 0-9/*"), Some((0, None)));
        assert_eq!(super::parse_content_range("items 0-1/2"), None);
        assert_eq!(super::parse_content_range("bytes x-1/2"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
