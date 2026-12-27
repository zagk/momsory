//! Remote plugin market prototype.
//!
//! Mirrors the remote theme gallery (`remote_themes.rs`) for plugins:
//!
//! * Index URL: `MOMSORY_GPUI_PLUGIN_INDEX` (full URL of an `index.json`),
//!   falling back to [`DEFAULT_PLUGIN_INDEX_URL`] (planned GitHub Pages host of
//!   the `momsory-plugins` repository, not published yet).
//! * Index fetch: WinHTTP GET with the last good index cached at
//!   `<config>/plugin-gallery/index.json` keyed by URL (offline fallback).
//! * Package download: the entry's `file` (resolved relative to the index URL
//!   via the same rules as themes) is fetched with an 8 MiB cap, SHA-256 is
//!   verified when the index supplies `sha256`, and the ZIP is unpacked **in
//!   memory** with strict limits (≤ 64 entries, ≤ 8 MiB per file, ≤ 16 MiB
//!   total, safe relative paths only, no duplicates). Hidden metadata entries
//!   (`__MACOSX/…`, `.DS_Store`, …) are skipped; traversal/absolute paths and
//!   backslashes reject the whole package.
//! * Installation: the resulting `path -> bytes` map is validated and written
//!   by `AppCore::install_user_plugin(expected_id, &files)` into
//!   `<config>/plugins/<id>/` (manifest checked with `plugin-host`,
//!   gallery/index id must match `plugin.json`, built-in ids rejected, staging
//!   folder + atomic swap). Uninstall uses `AppCore::remove_user_plugin`.
//!
//! Index schema (`version: 1`):
//! ```json
//! {
//!   "version": 1,
//!   "name": "Momsory Plugins",
//!   "updated": "2026-12-27",
//!   "plugins": [
//!     {
//!       "id": "pulse-lines",
//!       "name": "Pulse Lines",
//!       "version": "1.0.0",
//!       "author": "momsory",
//!       "description": "…",
//!       "kind": "visualizer",
//!       "permissions": ["spectrum"],
//!       "file": "plugins/pulse-lines.zip",
//!       "sha256": "<optional 64-char hex>"
//!     }
//!   ]
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::remote_themes::{self, cache_dir as themes_cache_dir, http_get, sha256_hex};

/// Environment variable holding the full URL of the plugin index JSON.
pub const PLUGIN_INDEX_ENV: &str = "MOMSORY_GPUI_PLUGIN_INDEX";
/// Placeholder GitHub Pages URL of the planned `momsory-plugins` repository.
pub const DEFAULT_PLUGIN_INDEX_URL: &str = "https://zagk.github.io/momsory-plugins/index.json";
/// Reject indexes larger than this (256 KiB).
pub const MAX_INDEX_BYTES: usize = 256 * 1024;
/// Reject plugin ZIP downloads larger than this (8 MiB).
pub const MAX_PLUGIN_ZIP_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of entries in a plugin ZIP.
pub const MAX_ZIP_ENTRIES: usize = 64;
/// Maximum uncompressed size of a single plugin file (8 MiB).
pub const MAX_PLUGIN_FILE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum uncompressed size of the whole plugin package (16 MiB).
pub const MAX_PLUGIN_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
/// Folder name (next to `plugins/`) holding the cached plugin index.
pub const CACHE_DIR_NAME: &str = "plugin-gallery";
/// Plugin kinds the prototype can host.
pub const PLUGIN_KINDS: [&str; 4] = ["dsp", "visualizer", "action", "vumeter"];

/// A remote plugin market index (`index.json`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginIndex {
    pub version: u32,
    pub name: String,
    pub updated: String,
    pub plugins: Vec<RemotePluginEntry>,
}

impl Default for PluginIndex {
    fn default() -> Self {
        Self {
            version: 1,
            name: String::new(),
            updated: String::new(),
            plugins: Vec::new(),
        }
    }
}

/// One plugin listed in a remote plugin index.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemotePluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    #[serde(alias = "description")]
    pub about: String,
    pub kind: String,
    pub permissions: Vec<String>,
    /// Plugin ZIP path relative to the index URL, or an absolute http(s) URL.
    pub file: String,
    /// Optional lowercase hex SHA-256 of the ZIP file.
    pub sha256: String,
}

/// Result of [`fetch_index`].
#[derive(Clone, Debug)]
pub struct IndexFetch {
    pub index: PluginIndex,
    pub from_cache: bool,
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedIndex {
    url: String,
    fetched_at: u64,
    index: PluginIndex,
}

/// Returns the configured plugin index URL: `MOMSORY_GPUI_PLUGIN_INDEX` when
/// set and non-empty, otherwise [`DEFAULT_PLUGIN_INDEX_URL`].
pub fn resolve_index_url() -> String {
    std::env::var(PLUGIN_INDEX_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PLUGIN_INDEX_URL.to_string())
}

/// Cache folder for the plugin index (`<config>/plugin-gallery`), derived from
/// the user plugin folder (`<config>/plugins`).
pub fn cache_dir(plugins_dir: &Path) -> PathBuf {
    let parent = plugins_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    match parent {
        Some(parent) => parent.join(CACHE_DIR_NAME),
        None => themes_cache_dir(plugins_dir),
    }
}

fn valid_permission(token: &str) -> bool {
    (2..=24).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !token.starts_with('-')
        && !token.ends_with('-')
}

/// Parses and validates a plugin index. Rejects wrong versions, invalid or
/// built-in-colliding ids, duplicate ids, unknown kinds, malformed permission
/// tokens, missing `file` values and bad `sha256` digests.
pub fn parse_index(raw: &str) -> Result<PluginIndex, String> {
    let mut index: PluginIndex = serde_json::from_str(raw)
        .map_err(|error| format!("원격 플러그인 인덱스 JSON 파싱 실패: {error}"))?;
    if index.version == 0 {
        index.version = 1;
    }
    if index.version != 1 {
        return Err(format!(
            "지원하지 않는 원격 플러그인 인덱스 버전입니다: {} (version 1만 지원)",
            index.version
        ));
    }
    if index.name.trim().is_empty() {
        index.name = "Momsory Plugins".to_string();
    }
    let builtin_ids = app_core::builtin_plugin_ids();
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(index.plugins.len());
    for mut entry in index.plugins {
        entry.id = entry.id.trim().to_string();
        if !valid_plugin_id(&entry.id) {
            return Err(format!(
                "원격 플러그인 인덱스에 잘못된 id가 있습니다: '{}' (소문자·숫자·-, 2~64자)",
                entry.id
            ));
        }
        if builtin_ids.iter().any(|builtin| builtin == &entry.id) {
            return Err(format!(
                "원격 플러그인 id가 내장 플러그인과 겹칩니다: {}",
                entry.id
            ));
        }
        if !seen.insert(entry.id.clone()) {
            return Err(format!(
                "원격 플러그인 인덱스에 중복된 id가 있습니다: {}",
                entry.id
            ));
        }
        entry.name = entry.name.trim().to_string();
        if entry.name.is_empty() {
            entry.name = entry.id.clone();
        }
        entry.version = entry
            .version
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string();
        if entry.version.is_empty()
            || !entry.version.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+' | b'_')
            })
        {
            return Err(format!(
                "플러그인 '{}'의 version이 올바르지 않습니다: '{}'",
                entry.id, entry.version
            ));
        }
        entry.author = entry.author.trim().to_string();
        entry.about = entry.about.trim().to_string();
        entry.kind = entry.kind.trim().to_ascii_lowercase();
        if !PLUGIN_KINDS.contains(&entry.kind.as_str()) {
            return Err(format!(
                "플러그인 '{}'의 kind가 지원되지 않습니다: '{}' (dsp/visualizer/action/vumeter)",
                entry.id, entry.kind
            ));
        }
        let mut permissions = Vec::new();
        for token in entry.permissions.into_iter().take(9) {
            let token = token.trim().to_ascii_lowercase();
            if token.is_empty() {
                continue;
            }
            if !valid_permission(&token) {
                return Err(format!(
                    "플러그인 '{}'의 권한 토큰이 올바르지 않습니다: '{token}'",
                    entry.id
                ));
            }
            if !permissions.contains(&token) {
                permissions.push(token);
            }
        }
        if permissions.len() > 8 {
            return Err(format!(
                "플러그인 '{}'의 권한이 너무 많습니다 (최대 8개)",
                entry.id
            ));
        }
        entry.permissions = permissions;
        entry.file = entry.file.trim().to_string();
        if entry.file.is_empty() {
            return Err(format!("플러그인 '{}'에 file 경로가 없습니다", entry.id));
        }
        entry.sha256 = entry.sha256.trim().to_ascii_lowercase();
        if !entry.sha256.is_empty()
            && (entry.sha256.len() != 64
                || !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(format!(
                "플러그인 '{}'의 sha256이 64자리 16진수가 아닙니다",
                entry.id
            ));
        }
        entries.push(entry);
    }
    index.plugins = entries;
    Ok(index)
}

/// Same kebab rule as plugin ids in `plugin-host`.
pub fn valid_plugin_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("폴더를 찾을 수 없습니다: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("폴더를 만들 수 없습니다 ({}): {error}", parent.display()))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{file_name}.tmp"));
    fs::write(&tmp, bytes)
        .map_err(|error| format!("파일을 쓸 수 없습니다 ({}): {error}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("파일을 교체할 수 없습니다 ({}): {error}", path.display())
    })
}

/// Writes the cached plugin index (`<config>/plugin-gallery/index.json`).
pub fn save_cached_index(
    plugins_dir: &Path,
    url: &str,
    index: &PluginIndex,
    fetched_at: u64,
) -> Result<(), String> {
    let payload = CachedIndex {
        url: url.to_string(),
        fetched_at,
        index: index.clone(),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|error| format!("캐시 인덱스 직렬화 실패: {error}"))?;
    write_atomic(&cache_dir(plugins_dir).join("index.json"), json.as_bytes())
}

/// Loads the cached plugin index when it was fetched from the same URL.
pub fn load_cached_index(plugins_dir: &Path, url: &str) -> Result<(PluginIndex, u64), String> {
    let path = cache_dir(plugins_dir).join("index.json");
    let raw = fs::read_to_string(&path).map_err(|error| {
        format!(
            "캐시된 플러그인 인덱스가 없습니다 ({}): {error}",
            path.display()
        )
    })?;
    let payload: CachedIndex = serde_json::from_str(&raw)
        .map_err(|error| format!("캐시된 플러그인 인덱스 파싱 실패: {error}"))?;
    if payload.url != url {
        return Err(format!(
            "캐시된 플러그인 인덱스는 다른 URL용입니다: {}",
            payload.url
        ));
    }
    let normalized = parse_index(
        &serde_json::to_string(&payload.index)
            .map_err(|error| format!("캐시된 플러그인 인덱스 직렬화 실패: {error}"))?,
    )?;
    Ok((normalized, payload.fetched_at))
}

/// Fetches `url`, validates it, caches it, and falls back to the cached index
/// for the same URL when the network fetch or validation fails.
pub fn fetch_index(url: &str, plugins_dir: &Path) -> Result<IndexFetch, String> {
    let fetched = http_get(url, MAX_INDEX_BYTES).and_then(|bytes| {
        let text = String::from_utf8(bytes)
            .map_err(|_| "원격 플러그인 인덱스가 UTF-8 텍스트가 아닙니다".to_string())?;
        parse_index(&text)
    });
    match fetched {
        Ok(index) => {
            let _ = save_cached_index(plugins_dir, url, &index, now_unix());
            Ok(IndexFetch {
                index,
                from_cache: false,
                warning: None,
            })
        }
        Err(error) => match load_cached_index(plugins_dir, url) {
            Ok((index, fetched_at)) => Ok(IndexFetch {
                index,
                from_cache: true,
                warning: Some(format!("{error} · 캐시 시각 {fetched_at}")),
            }),
            Err(_) => Err(format!(
                "원격 플러그인 인덱스를 불러오지 못했습니다: {error}"
            )),
        },
    }
}

fn archive_entry_is_hidden(name: &str) -> bool {
    name == "__MACOSX"
        || name.starts_with("__MACOSX/")
        || name
            .split('/')
            .any(|segment| segment.starts_with('.') && segment != "." && segment != "..")
}

/// Unpacks a plugin ZIP fully in memory into `relative path -> bytes`.
/// Directories and hidden metadata entries are skipped; traversal/absolute
/// paths, backslashes, duplicates and oversized archives reject the package.
pub fn extract_plugin_zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|error| format!("플러그인 ZIP 형식 오류: {error}"))?;
    if archive.is_empty() || archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "플러그인 ZIP 항목 수가 올바르지 않습니다 (최대 {MAX_ZIP_ENTRIES}개)"
        ));
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total: usize = 0;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("플러그인 ZIP 항목 오류: {error}"))?;
        let raw_name = entry
            .name()
            .map_err(|error| format!("플러그인 ZIP 항목 이름 오류: {error}"))?
            .to_string();
        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            continue; // directory entry
        }
        if archive_entry_is_hidden(&raw_name) {
            continue; // __MACOSX / .DS_Store metadata
        }
        if !safe_archive_path(&raw_name) {
            return Err(format!(
                "플러그인 ZIP에 안전하지 않은 경로가 있습니다: '{raw_name}'"
            ));
        }
        if entry.size() > MAX_PLUGIN_FILE_BYTES as u64 {
            return Err(format!(
                "플러그인 파일이 너무 큽니다 (최대 8 MiB): {raw_name}"
            ));
        }
        let mut buffer = Vec::with_capacity(entry.size().min(256 * 1024) as usize);
        let mut limited = (&mut entry).take((MAX_PLUGIN_FILE_BYTES + 1) as u64);
        limited
            .read_to_end(&mut buffer)
            .map_err(|error| format!("플러그인 압축 해제 실패 ({raw_name}): {error}"))?;
        if buffer.len() > MAX_PLUGIN_FILE_BYTES {
            return Err(format!(
                "플러그인 파일이 너무 큽니다 (최대 8 MiB): {raw_name}"
            ));
        }
        total += buffer.len();
        if total > MAX_PLUGIN_PACKAGE_BYTES {
            return Err("플러그인 패키지가 너무 큽니다 (최대 16 MiB)".to_string());
        }
        if files.insert(raw_name.clone(), buffer).is_some() {
            return Err(format!("플러그인 ZIP에 중복된 경로가 있습니다: {raw_name}"));
        }
    }
    if files.is_empty() {
        return Err("플러그인 ZIP이 비어 있습니다".to_string());
    }
    Ok(files)
}

fn safe_archive_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 200
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
    {
        return false;
    }
    for segment in path.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.starts_with('.')
            || segment.ends_with('.')
            || segment.ends_with(' ')
        {
            return false;
        }
        if segment
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return false;
        }
    }
    true
}

/// Downloads the plugin ZIP for `entry`, verifies `sha256` when the index
/// supplies one, and returns the unpacked `relative path -> bytes` map ready
/// for `AppCore::install_user_plugin`.
pub fn fetch_plugin_package(
    index_url: &str,
    entry: &RemotePluginEntry,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let url = remote_themes::resolve_theme_url(index_url, &entry.file)
        .map_err(|error| format!("플러그인 파일 URL 오류: {error}"))?;
    let bytes = http_get(&url, MAX_PLUGIN_ZIP_BYTES)?;
    if !entry.sha256.is_empty() {
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(&entry.sha256) {
            return Err(format!(
                "플러그인 ZIP 해시가 인덱스와 다릅니다: 받음 {}… · 기대 {}…",
                &actual[..12],
                &entry.sha256[..entry.sha256.len().min(12)]
            ));
        }
    }
    extract_plugin_zip(&bytes)
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_PLUGIN_ZIP_BYTES, RemotePluginEntry, cache_dir, extract_plugin_zip, fetch_index,
        fetch_plugin_package, load_cached_index, parse_index, resolve_index_url, save_cached_index,
        sha256_hex, valid_plugin_id,
    };
    use std::fs;
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const PLUGIN_MANIFEST: &str = r#"{
      "abiVersion": 1,
      "id": "pulse-lines",
      "name": "Pulse Lines",
      "version": "1.0.0",
      "author": "tester",
      "description": "remote visualizer fixture",
      "kind": "visualizer",
      "entry": "visualizer.js"
    }"#;
    const PLUGIN_JS: &str =
        "function onFrame(data) { return [[\"circle\", 10, 10, 2, \"#fff\"]]; }";

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, options).expect("add zip dir");
                continue;
            }
            writer.start_file(*name, options).expect("start zip entry");
            writer.write_all(bytes).expect("write zip entry");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    fn valid_zip() -> Vec<u8> {
        build_zip(&[
            ("plugin.json", PLUGIN_MANIFEST.as_bytes()),
            ("visualizer.js", PLUGIN_JS.as_bytes()),
        ])
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "momsory-remote-plugins-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("plugins")).expect("temp plugins dir");
        dir
    }

    fn index_json(zip_sha: &str) -> String {
        format!(
            r#"{{
  "version": 1,
  "name": "Momsory Plugins (test)",
  "updated": "2026-12-27",
  "plugins": [
    {{ "id": "pulse-lines", "name": "Pulse Lines", "version": "1.0.0", "author": "tester", "description": "시각화 플러그인", "kind": "visualizer", "permissions": ["spectrum", "storage"], "file": "plugins/pulse-lines.zip", "sha256": "{zip_sha}" }},
    {{ "id": "bad-hash", "name": "Bad Hash", "version": "2.0.0", "kind": "action", "permissions": [], "file": "plugins/bad-hash.zip", "sha256": "{}" }},
    {{ "id": "missing-zip", "name": "Missing Zip", "version": "0.1.0", "kind": "dsp", "file": "plugins/missing.zip" }}
  ]
}}"#,
            "0".repeat(64)
        )
    }

    fn spawn_server(index_json: String, zip_bytes: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let count = requests.fetch_add(1, Ordering::SeqCst);
                let (status, body): (&str, Vec<u8>) = if count >= 4 {
                    ("500 Internal Server Error", b"gallery offline".to_vec())
                } else {
                    match path {
                        "/index.json" => ("200 OK", index_json.clone().into_bytes()),
                        "/plugins/pulse-lines.zip" => ("200 OK", zip_bytes.clone()),
                        "/plugins/bad-hash.zip" => ("200 OK", zip_bytes.clone()),
                        _ => ("404 Not Found", b"not found".to_vec()),
                    }
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/index.json")
    }

    #[test]
    fn index_url_env_and_cache_dir() {
        let previous = std::env::var(super::PLUGIN_INDEX_ENV).ok();
        unsafe {
            std::env::remove_var(super::PLUGIN_INDEX_ENV);
            assert_eq!(resolve_index_url(), super::DEFAULT_PLUGIN_INDEX_URL);
            std::env::set_var(super::PLUGIN_INDEX_ENV, " http://127.0.0.1:9/plugins.json ");
            assert_eq!(resolve_index_url(), "http://127.0.0.1:9/plugins.json");
            if let Some(previous) = previous {
                std::env::set_var(super::PLUGIN_INDEX_ENV, previous);
            }
        }
        let root = temp_dir("cache-dir");
        assert_eq!(
            cache_dir(&root.join("plugins")),
            root.join(super::CACHE_DIR_NAME)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parse_index_validates_ids_kinds_permissions_and_hashes() {
        let parsed = parse_index(&index_json(&"a".repeat(64))).expect("valid index");
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.plugins.len(), 3);
        let first = &parsed.plugins[0];
        assert_eq!(first.id, "pulse-lines");
        assert_eq!(first.kind, "visualizer");
        assert_eq!(
            first.permissions,
            vec!["spectrum".to_string(), "storage".to_string()]
        );
        assert_eq!(first.about, "시각화 플러그인");
        // `description` alias + defaults.
        let aliased = parse_index(
            r#"{"plugins":[{"id":"soft-visual","version":"v1.2.3","kind":"VISUALIZER","description":"별칭 설명","file":"soft.zip"}]}"#,
        )
        .expect("aliased index");
        assert_eq!(aliased.name, "Momsory Plugins");
        assert_eq!(aliased.plugins[0].name, "soft-visual");
        assert_eq!(aliased.plugins[0].version, "1.2.3");
        assert_eq!(aliased.plugins[0].kind, "visualizer");
        assert_eq!(aliased.plugins[0].about, "별칭 설명");
        assert!(aliased.plugins[0].permissions.is_empty());

        assert!(parse_index("not json").is_err());
        assert!(
            parse_index(r#"{"version":2,"plugins":[]}"#)
                .unwrap_err()
                .contains("버전")
        );
        assert!(
            parse_index(
                r#"{"plugins":[{"id":"Bad_ID","version":"1.0.0","kind":"action","file":"a.zip"}]}"#
            )
            .unwrap_err()
            .contains("id")
        );
        assert!(parse_index(r#"{"plugins":[{"id":"example-rings","version":"1.0.0","kind":"visualizer","file":"a.zip"}]}"#)
            .unwrap_err()
            .contains("내장"));
        assert!(parse_index(r#"{"plugins":[{"id":"ab","version":"1.0.0","kind":"action","file":"a.zip"},{"id":"ab","version":"1.0.0","kind":"action","file":"b.zip"}]}"#)
            .unwrap_err()
            .contains("중복"));
        assert!(parse_index(r#"{"plugins":[{"id":"no-kind-plugin","version":"1.0.0","kind":"wasm","file":"a.zip"}]}"#)
            .unwrap_err()
            .contains("kind"));
        assert!(parse_index(r#"{"plugins":[{"id":"bad-version","version":"1.0 beta","kind":"action","file":"a.zip"}]}"#)
            .unwrap_err()
            .contains("version"));
        assert!(parse_index(r#"{"plugins":[{"id":"bad-perm","version":"1.0.0","kind":"action","permissions":["Read Files"],"file":"a.zip"}]}"#)
            .unwrap_err()
            .contains("권한"));
        assert!(
            parse_index(
                r#"{"plugins":[{"id":"no-file","version":"1.0.0","kind":"action","file":"  "}]}"#
            )
            .unwrap_err()
            .contains("file")
        );
        assert!(parse_index(r#"{"plugins":[{"id":"bad-sha","version":"1.0.0","kind":"action","file":"a.zip","sha256":"xyz"}]}"#)
            .unwrap_err()
            .contains("sha256"));
        assert!(valid_plugin_id("pulse-lines"));
        assert!(!valid_plugin_id("a"));
        assert!(!valid_plugin_id("Pulse"));
        assert!(!valid_plugin_id("pulse--lines"));
        assert!(!valid_plugin_id("-pulse"));
        assert!(crate::remote_themes::valid_hex_color("#abc"));
    }

    #[test]
    fn zip_extraction_keeps_only_safe_relative_files() {
        let zip = build_zip(&[
            ("plugin.json", PLUGIN_MANIFEST.as_bytes()),
            ("visualizer.js", PLUGIN_JS.as_bytes()),
            ("assets/", b""),
            ("assets/icon.svg", b"<svg/>"),
            ("__MACOSX/._plugin.json", b"junk"),
            (".DS_Store", b"junk"),
        ]);
        let files = extract_plugin_zip(&zip).expect("valid zip extracts");
        assert_eq!(files.len(), 3);
        assert_eq!(files["plugin.json"], PLUGIN_MANIFEST.as_bytes());
        assert_eq!(files["visualizer.js"], PLUGIN_JS.as_bytes());
        assert_eq!(files["assets/icon.svg"], b"<svg/>");

        // Path traversal / absolute paths / backslashes reject the package.
        for bad in [
            "../evil.js",
            "assets/../../evil.js",
            "/abs.js",
            "C:/evil.js",
            "dir\\file.js",
            "assets//x.js",
            "./x.js",
        ] {
            let zip = build_zip(&[("plugin.json", PLUGIN_MANIFEST.as_bytes()), (bad, b"x")]);
            let error = extract_plugin_zip(&zip).unwrap_err();
            assert!(error.contains("안전하지 않은"), "bad={bad}: {error}");
        }
        // Empty / non-zip / metadata-only archives reject.
        assert!(extract_plugin_zip(&build_zip(&[("only-metadata", b"1")])).is_ok());
        assert!(extract_plugin_zip(b"not a zip").is_err());
        assert!(
            extract_plugin_zip(&build_zip(&[("__MACOSX/._x", b"j")]))
                .unwrap_err()
                .contains("비어")
        );
        // Too many entries.
        let names: Vec<String> = (0..(super::MAX_ZIP_ENTRIES + 1))
            .map(|i| format!("f{i}.js"))
            .collect();
        let entries: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (name.as_str(), b"x" as &[u8]))
            .collect();
        assert!(
            extract_plugin_zip(&build_zip(&entries))
                .unwrap_err()
                .contains("항목 수")
        );
        let _ = MAX_PLUGIN_ZIP_BYTES;
    }

    #[test]
    fn fetch_index_and_package_with_offline_cache() {
        let root = temp_dir("net");
        let plugins = root.join("plugins");
        let zip_bytes = valid_zip();
        let index_url = spawn_server(index_json(&sha256_hex(&zip_bytes)), zip_bytes);

        let fetched = fetch_index(&index_url, &plugins).expect("index fetch");
        assert!(!fetched.from_cache);
        assert_eq!(fetched.index.plugins.len(), 3);
        assert!(
            root.join(super::CACHE_DIR_NAME)
                .join("index.json")
                .is_file()
        );

        // Good package: hash verified then unpacked in memory.
        let good = &fetched.index.plugins[0];
        let files = fetch_plugin_package(&index_url, good).expect("package downloads");
        assert_eq!(files["plugin.json"], PLUGIN_MANIFEST.as_bytes());
        assert_eq!(files["visualizer.js"], PLUGIN_JS.as_bytes());

        // Wrong hash (signature of the package vs index) is rejected.
        let bad = &fetched.index.plugins[1];
        let error = fetch_plugin_package(&index_url, bad).unwrap_err();
        assert!(error.contains("해시"), "unexpected error: {error}");

        // Missing file: HTTP 404.
        let missing = &fetched.index.plugins[2];
        let error = fetch_plugin_package(&index_url, missing).unwrap_err();
        assert!(error.contains("404"), "unexpected error: {error}");

        // Test server answers 500 from the 5th request: same URL uses the cache.
        let cached = fetch_index(&index_url, &plugins).expect("cached fallback");
        assert!(cached.from_cache);
        assert!(
            cached
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("500"))
        );
        assert_eq!(cached.index, fetched.index);
        let other_url = index_url.replace("/index.json", "/other.json");
        assert!(fetch_index(&other_url, &plugins).is_err());

        // Cache round trip is scoped to the URL.
        let (loaded, _) = load_cached_index(&plugins, &index_url).unwrap();
        assert_eq!(loaded, fetched.index);
        assert!(load_cached_index(&plugins, &other_url).is_err());
        save_cached_index(&plugins, "http://x.test/index.json", &loaded, 5).unwrap();
        assert!(load_cached_index(&plugins, &index_url).is_err());

        // Connection refused without cache is a clean error.
        let dead = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .unwrap();
        let dead_url = format!("http://{dead}/index.json");
        assert!(fetch_index(&dead_url, &plugins).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_plugin_package_rejects_non_http_and_unlisted_entry_shapes() {
        let entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            file: "file:///C:/evil.zip".to_string(),
            ..Default::default()
        };
        let error = fetch_plugin_package("http://127.0.0.1:9/index.json", &entry).unwrap_err();
        assert!(error.contains("URL"), "unexpected error: {error}");
    }
}
