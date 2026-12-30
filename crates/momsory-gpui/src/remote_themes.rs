//! Remote theme gallery prototype.
//!
//! * Index URL: `MOMSORY_GPUI_THEME_INDEX` (full URL of an `index.json`)
//!   falling back to [`DEFAULT_THEME_INDEX_URL`] (the GitHub Pages host of
//!   the `momsory-themes` repository).
//! * Index fetch: plain HTTP(S) GET through WinHTTP (`http.dll`, system TLS and
//!   proxy support, no extra TLS crate). The last successfully fetched index
//!   is cached at `<config>/theme-gallery/index.json` keyed by its URL; when a
//!   later fetch fails (offline / server error / bad JSON) the cached index is
//!   returned instead with `from_cache = true`.
//! * Theme download: `file` from the index is resolved relative to the index
//!   URL (or used as-is when absolute `http(s)://`), downloaded with a 64 KiB
//!   cap, verified against `sha256` when the index provides one, validated as
//!   a Momsory theme (`palette::validate_theme_file`) and written atomically to
//!   `<config>/themes/<id>.json`, where the normal local theme loader picks it
//!   up (Try on / Keep it / delete work exactly like any user theme).
//! * Bundled fonts: an entry may list up to 8 `fonts` (`file` resolved like the
//!   theme `file`, optional `sha256`; `*.ttf` / `*.otf` / `*.woff2` / `*.woff`,
//!   8 MiB each, 16 MiB in total). Every font is downloaded and hash-checked
//!   before anything is written; on success the files land in
//!   `<config>/themes/<id>/fonts/` (stale fonts of a previous bundle are
//!   removed) and the theme reload registers them with GPUI's text system so
//!   `fonts.ui` / `fonts.mono` stacks can name them. WOFF2/WOFF files are kept
//!   compressed on disk and decoded to SFNT bytes when they are registered
//!   (see `font_bundles::font_bytes_for_text_system`).
//!
//! Index schema (`version: 1`):
//! ```json
//! {
//!   "version": 1,
//!   "name": "Momsory Themes",
//!   "updated": "2026-12-27",
//!   "themes": [
//!     {
//!       "id": "aurora-dusk",
//!       "name": "Aurora Dusk",
//!       "author": "momsory",
//!       "about": "…",
//!       "tags": ["dark", "aurora"],
//!       "mode": "dark",
//!       "version": "1.0.0",
//!       "file": "themes/aurora-dusk.json",
//!       "sha256": "<optional 64-char hex>",
//!       "fonts": [
//!         { "file": "themes/aurora/Inter-Regular.ttf", "sha256": "<optional 64-char hex>" }
//!       ]
//!     }
//!   ],
//!   "revoked": ["withdrawn-theme-id"]
//! }
//! ```
//!
//! `revoked` (optional, ≤ 256 kebab ids, no duplicates/built-in ids) lists
//! themes withdrawn by the gallery. The UI hides their remote cards and warns
//! when a revoked theme is still installed locally; installed copies are never
//! deleted automatically. Successful installs are recorded in
//! `<config>/theme-gallery/installed.json` (`{ "<id>": { version, sha256 } }`)
//! so the gallery can offer `업데이트` when the index publishes a newer version
//! or a changed file hash.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::font_bundles::{
    MAX_BUNDLE_FONT_BYTES, MAX_BUNDLE_FONTS, MAX_BUNDLE_TOTAL_BYTES, bundle_fonts_dir,
    is_bundle_font_file,
};
use crate::palette::{is_builtin_theme, validate_theme_file};

/// Environment variable holding the full URL of the gallery index JSON.
pub const THEME_INDEX_ENV: &str = "MOMSORY_GPUI_THEME_INDEX";
/// Default GitHub Pages index of the `momsory-themes` repository.
pub const DEFAULT_THEME_INDEX_URL: &str = "https://zagk.github.io/momsory-themes/index.json";
/// Reject indexes larger than this (256 KiB).
pub const MAX_INDEX_BYTES: usize = 256 * 1024;
/// Reject theme files larger than this (64 KiB).
pub const MAX_THEME_BYTES: usize = 64 * 1024;
/// Folder name created next to the user `themes` folder for the index cache.
pub const CACHE_DIR_NAME: &str = "theme-gallery";

/// A remote theme gallery index (`index.json`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemeIndex {
    pub version: u32,
    pub name: String,
    pub updated: String,
    pub themes: Vec<RemoteThemeEntry>,
    /// Theme ids withdrawn from the gallery by the index maintainer. Installed
    /// copies stay on disk (and remain applyable) but the gallery warns about
    /// them and hides their remote cards.
    pub revoked: Vec<String>,
}

impl Default for ThemeIndex {
    fn default() -> Self {
        Self {
            version: 1,
            name: String::new(),
            updated: String::new(),
            themes: Vec::new(),
            revoked: Vec::new(),
        }
    }
}

/// Maximum number of `revoked` theme ids accepted in one index.
pub const MAX_REVOKED_THEMES: usize = 256;

/// One theme listed in a remote index.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteThemeEntry {
    pub id: String,
    pub name: String,
    pub author: String,
    #[serde(alias = "description")]
    pub about: String,
    pub tags: Vec<String>,
    pub mode: String,
    pub version: String,
    /// Theme JSON path relative to the index URL, or an absolute http(s) URL.
    pub file: String,
    /// Optional lowercase hex SHA-256 of the theme file.
    pub sha256: String,
    /// Optional color summary so remote cards can show a preview before the
    /// theme is downloaded (`bg` and `accent` are required when present).
    pub preview: Option<RemoteThemePreview>,
    /// Optional bundled font files installed to `<themes>/<id>/fonts/`.
    pub fonts: Vec<RemoteThemeFont>,
}

/// One bundled font listed in a remote theme entry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteThemeFont {
    /// Font path relative to the index URL, or an absolute http(s) URL.
    /// The file name must end in `.ttf`, `.otf`, `.woff2` or `.woff`.
    pub file: String,
    /// Optional lowercase hex SHA-256 of the font file.
    pub sha256: String,
}

/// Color summary embedded in a remote index entry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteThemePreview {
    pub bg: String,
    pub panel: String,
    pub text: String,
    pub accent: String,
    pub accent_alt: String,
}

/// Result of [`fetch_index`].
#[derive(Clone, Debug)]
pub struct IndexFetch {
    pub index: ThemeIndex,
    /// True when the network fetch failed and the cached index was returned.
    pub from_cache: bool,
    /// Fetch error that caused the cache fallback.
    pub warning: Option<String>,
}

/// Which remote themes were installed from the gallery, and at which version
/// and SHA-256. Stored in `<config>/theme-gallery/installed.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct InstalledThemeMeta {
    pub version: String,
    pub sha256: String,
}

/// How a remote theme entry relates to the locally installed copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeInstallState {
    NotInstalled,
    /// Installed at the same version and (when known) the same file hash.
    Installed,
    /// Installed, but the index offers a newer version or a different hash at
    /// the same version.
    UpdateAvailable,
}

pub(crate) fn installed_meta_path(themes_dir: &Path) -> PathBuf {
    cache_dir(themes_dir).join("installed.json")
}

/// Loads `<config>/theme-gallery/installed.json`; missing or corrupt files
/// read as an empty map (install metadata is advisory only).
pub fn load_installed(themes_dir: &Path) -> BTreeMap<String, InstalledThemeMeta> {
    let Ok(bytes) = fs::read(installed_meta_path(themes_dir)) else {
        return BTreeMap::new();
    };
    if bytes.len() > 256 * 1024 {
        return BTreeMap::new();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Writes the installed-theme metadata map atomically (temp file + rename in
/// the same cache folder).
pub fn save_installed(
    themes_dir: &Path,
    map: &BTreeMap<String, InstalledThemeMeta>,
) -> Result<(), String> {
    let dir = cache_dir(themes_dir);
    fs::create_dir_all(&dir)
        .map_err(|error| format!("설치 기록 폴더를 만들지 못했습니다: {error}"))?;
    let bytes = serde_json::to_vec_pretty(map)
        .map_err(|error| format!("설치 기록 직렬화 실패: {error}"))?;
    let path = installed_meta_path(themes_dir);
    let temp = dir.join(format!(".installed-{}.tmp", std::process::id()));
    fs::write(&temp, bytes).map_err(|error| format!("설치 기록 쓰기 실패: {error}"))?;
    fs::rename(&temp, &path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("설치 기록 저장 실패: {error}")
    })
}

/// Records a successful install of `id` at `version` with `sha256`, returning
/// the reloaded metadata map.
pub fn record_installed(
    themes_dir: &Path,
    id: &str,
    version: &str,
    sha256: &str,
) -> Result<BTreeMap<String, InstalledThemeMeta>, String> {
    let mut map = load_installed(themes_dir);
    map.insert(
        id.to_string(),
        InstalledThemeMeta {
            version: version.trim().to_string(),
            sha256: sha256.trim().to_ascii_lowercase(),
        },
    );
    save_installed(themes_dir, &map)?;
    Ok(map)
}

/// Forgets the install record for `id` (called when the user deletes a theme).
/// A missing record is not an error; the file is only rewritten when it
/// changed.
pub fn forget_installed(
    themes_dir: &Path,
    id: &str,
) -> Result<BTreeMap<String, InstalledThemeMeta>, String> {
    let mut map = load_installed(themes_dir);
    if map.remove(id).is_some() {
        save_installed(themes_dir, &map)?;
    }
    Ok(map)
}

/// Drops install records whose theme id is not in `keep` (the local user theme
/// files that still exist) and rewrites `installed.json` only when something
/// was removed. Returns the pruned map and how many records were dropped.
/// Called on gallery refresh so records left behind by themes deleted outside
/// the app do not survive (a later hand-made or imported theme with the same
/// id would otherwise look like the installed remote package).
pub fn prune_installed(
    themes_dir: &Path,
    keep: &BTreeSet<String>,
) -> Result<(BTreeMap<String, InstalledThemeMeta>, usize), String> {
    let mut map = load_installed(themes_dir);
    let before = map.len();
    map.retain(|id, _| keep.contains(id));
    let removed = before - map.len();
    if removed > 0 {
        save_installed(themes_dir, &map)?;
    }
    Ok((map, removed))
}

/// Decides what the gallery should offer for `entry` given its local install
/// metadata (`None` = not installed locally; callers pass `None` when the
/// local theme file no longer exists).
pub fn theme_install_state(
    entry: &RemoteThemeEntry,
    installed: Option<&InstalledThemeMeta>,
) -> ThemeInstallState {
    let Some(meta) = installed else {
        return ThemeInstallState::NotInstalled;
    };
    let version_order = if entry.version.is_empty() || meta.version.is_empty() {
        std::cmp::Ordering::Equal
    } else {
        crate::updater::compare_versions(&entry.version, &meta.version)
    };
    let hash_changed = !entry.sha256.is_empty()
        && !meta.sha256.is_empty()
        && !entry.sha256.eq_ignore_ascii_case(&meta.sha256);
    if version_order == std::cmp::Ordering::Greater
        || (version_order == std::cmp::Ordering::Equal && hash_changed)
    {
        ThemeInstallState::UpdateAvailable
    } else {
        ThemeInstallState::Installed
    }
}

/// Whether a remote theme download may replace local files the gallery does
/// not manage (`<themes>/<id>.json` or a non-bundle `<themes>/<id>/` folder
/// without an `installed.json` record for `id`, e.g. a user-authored or
/// imported theme that uses the same id as a remote entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverwritePolicy {
    /// Refuse the install (checked before the download and again right before
    /// writing). The default for callers without a user confirmation.
    Refuse,
    /// The user confirmed `덮어쓰기 확인`; replace the unmanaged local copy.
    Allow,
}

/// True when installing theme `id` would replace local files the gallery does
/// not manage: `<themes>/<id>.json`, or a `<themes>/<id>/` folder without
/// `theme.json`. A bundle folder (`theme.json` inside) owns its id and is
/// refused by [`install_theme_bytes_with_fonts`] instead. An install record
/// for `id` marks the local copy as gallery-managed (`다시 받기`/`업데이트`).
pub fn has_unmanaged_local_theme(
    themes_dir: &Path,
    id: &str,
    installed: &BTreeMap<String, InstalledThemeMeta>,
) -> bool {
    if installed.contains_key(id) {
        return false;
    }
    themes_dir.join(format!("{id}.json")).is_file()
        || (themes_dir.join(id).is_dir() && !crate::palette::is_bundle_theme_dir(themes_dir, id))
}

/// [`has_unmanaged_local_theme`] against the on-disk install record
/// (`theme-gallery/installed.json`), used both by the UI overwrite gate and
/// the write path so they cannot disagree about a stale in-memory map.
pub fn unmanaged_theme_conflict(themes_dir: &Path, id: &str) -> bool {
    has_unmanaged_local_theme(themes_dir, id, &load_installed(themes_dir))
}

fn refuse_unmanaged_theme_overwrite(themes_dir: &Path, id: &str) -> Result<(), String> {
    if unmanaged_theme_conflict(themes_dir, id) {
        return Err(format!(
            "같은 id의 로컬 테마 파일 또는 폴더가 이미 있습니다: {id} — 덮어쓰려면 '덮어쓰기 확인'을 한 번 더 누르세요"
        ));
    }
    Ok(())
}

/// Result of a successful theme install.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct InstalledTheme {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub bytes: usize,
    pub sha256: String,
    /// Number of bundled font files written to `<themes>/<id>/fonts/`.
    pub fonts: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedIndex {
    url: String,
    fetched_at: u64,
    index: ThemeIndex,
}

/// Returns the configured index URL: `MOMSORY_GPUI_THEME_INDEX` when set and
/// non-empty, otherwise [`DEFAULT_THEME_INDEX_URL`].
pub fn resolve_index_url() -> String {
    std::env::var(THEME_INDEX_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_THEME_INDEX_URL.to_string())
}

/// Cache folder for the index (`<config>/theme-gallery`), derived from the
/// user theme folder (`<config>/themes`).
pub fn cache_dir(themes_dir: &Path) -> PathBuf {
    themes_dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.join(CACHE_DIR_NAME))
        .unwrap_or_else(|| themes_dir.join(CACHE_DIR_NAME))
}

/// Same kebab-case rule the theme loader uses for user theme file names.
pub fn valid_theme_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

/// Accepts `#rgb` / `#rrggbb` (the only color syntax theme files allow).
pub fn valid_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 3 || hex.len() == 6) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Parses and validates an index JSON string. Rejects wrong versions, bad or
/// built-in-colliding ids, duplicate ids, missing `file` values and malformed
/// `sha256` digests, so the gallery UI can trust every listed entry.
pub fn parse_index(raw: &str) -> Result<ThemeIndex, String> {
    let raw = crate::palette::strip_bom(raw);
    let mut index: ThemeIndex = serde_json::from_str(raw)
        .map_err(|error| format!("원격 인덱스 JSON 파싱 실패: {error}"))?;
    if index.version == 0 {
        index.version = 1;
    }
    if index.version != 1 {
        return Err(format!(
            "지원하지 않는 원격 인덱스 버전입니다: {} (version 1만 지원)",
            index.version
        ));
    }
    if index.name.trim().is_empty() {
        index.name = "Momsory Themes".to_string();
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(index.themes.len());
    for mut entry in index.themes {
        entry.id = entry.id.trim().to_string();
        if !valid_theme_id(&entry.id) {
            return Err(format!(
                "원격 인덱스에 잘못된 테마 id가 있습니다: '{}' (소문자·숫자·-, 2~64자)",
                entry.id
            ));
        }
        if is_builtin_theme(&entry.id) {
            return Err(format!("원격 테마 id가 내장 테마와 겹칩니다: {}", entry.id));
        }
        if !seen.insert(entry.id.clone()) {
            return Err(format!(
                "원격 인덱스에 중복된 테마 id가 있습니다: {}",
                entry.id
            ));
        }
        entry.name = entry.name.trim().to_string();
        if entry.name.is_empty() {
            entry.name = entry.id.clone();
        }
        entry.author = entry.author.trim().to_string();
        entry.about = entry.about.trim().to_string();
        entry.mode = entry.mode.trim().to_ascii_lowercase();
        entry.version = entry.version.trim().to_string();
        entry.tags = entry
            .tags
            .into_iter()
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .take(8)
            .collect();
        entry.file = entry.file.trim().to_string();
        if entry.file.is_empty() {
            return Err(format!("테마 '{}'에 file 경로가 없습니다", entry.id));
        }
        entry.sha256 = entry.sha256.trim().to_ascii_lowercase();
        if !entry.sha256.is_empty()
            && (entry.sha256.len() != 64
                || !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(format!(
                "테마 '{}'의 sha256이 64자리 16진수가 아닙니다",
                entry.id
            ));
        }
        entry.preview = entry.preview.and_then(normalize_preview);
        entry.fonts = normalize_fonts(&entry.id, entry.fonts)?;
        entries.push(entry);
    }
    index.themes = entries;
    if index.revoked.len() > MAX_REVOKED_THEMES {
        return Err(format!(
            "원격 인덱스의 revoked 항목이 너무 많습니다 ({}개 > 최대 {MAX_REVOKED_THEMES}개)",
            index.revoked.len()
        ));
    }
    let mut revoked = Vec::new();
    let mut revoked_seen = BTreeSet::new();
    for raw in std::mem::take(&mut index.revoked) {
        let id = raw.trim().to_ascii_lowercase();
        if !valid_theme_id(&id) {
            return Err(format!(
                "원격 인덱스 revoked에 잘못된 테마 id가 있습니다: '{id}' (소문자·숫자·-, 2~64자)"
            ));
        }
        if is_builtin_theme(&id) {
            return Err(format!(
                "원격 인덱스 revoked에 내장 테마 id가 있습니다: {id}"
            ));
        }
        if revoked_seen.insert(id.clone()) {
            revoked.push(id);
        }
    }
    index.revoked = revoked;
    Ok(index)
}

/// Validates the optional bundled font list of one index entry: at most
/// [`MAX_BUNDLE_FONTS`] files, each a `*.ttf` / `*.otf` / `*.woff2` / `*.woff`
/// URL-relative (or absolute http(s)) path that passes the same checks as the
/// theme `file`, unique file names, and an optional 64-char hex SHA-256.
fn normalize_fonts(
    theme_id: &str,
    fonts: Vec<RemoteThemeFont>,
) -> Result<Vec<RemoteThemeFont>, String> {
    if fonts.len() > MAX_BUNDLE_FONTS {
        return Err(format!(
            "테마 '{theme_id}'의 fonts가 너무 많습니다 ({}개 > 최대 {MAX_BUNDLE_FONTS}개)",
            fonts.len()
        ));
    }
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::with_capacity(fonts.len());
    for mut font in fonts {
        font.file = font.file.trim().to_string();
        if font.file.is_empty() {
            return Err(format!("테마 '{theme_id}'에 fonts[].file 경로가 없습니다"));
        }
        resolve_theme_url("https://gallery.invalid/index.json", &font.file)
            .map_err(|error| format!("테마 '{theme_id}'의 번들 폰트: {error}"))?;
        let Some(name) = font_file_name(&font.file) else {
            return Err(format!(
                "테마 '{theme_id}'의 번들 폰트 '{}'는 .ttf/.otf/.woff/.woff2 파일이어야 합니다",
                font.file
            ));
        };
        font.sha256 = font.sha256.trim().to_ascii_lowercase();
        if !font.sha256.is_empty() && !valid_sha256_hex(&font.sha256) {
            return Err(format!(
                "테마 '{theme_id}'의 번들 폰트 '{name}' sha256이 64자리 16진수가 아닙니다"
            ));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!(
                "테마 '{theme_id}'에 중복된 번들 폰트 파일 이름이 있습니다: {name}"
            ));
        }
        normalized.push(font);
    }
    Ok(normalized)
}

fn valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// File name of a bundled font URL/path: the last path segment (ignoring any
/// `?query` / `#fragment`), accepted only when it is a plain `*.ttf` /
/// `*.otf` / `*.woff2` / `*.woff` file name. Returns the decoded-stable name
/// used inside `fonts/`.
fn font_file_name(file: &str) -> Option<String> {
    let without_query = file.split(['?', '#']).next().unwrap_or(file);
    let name = without_query
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(without_query);
    if is_bundle_font_file(name) {
        Some(name.to_string())
    } else {
        None
    }
}

/// Normalizes an optional index preview: `bg` and `accent` must be valid hex
/// colors (otherwise the preview is dropped), missing optional colors are
/// derived from `bg`/`text`/`accent`.
fn normalize_preview(mut preview: RemoteThemePreview) -> Option<RemoteThemePreview> {
    preview.bg = preview.bg.trim().to_ascii_lowercase();
    preview.panel = preview.panel.trim().to_ascii_lowercase();
    preview.text = preview.text.trim().to_ascii_lowercase();
    preview.accent = preview.accent.trim().to_ascii_lowercase();
    preview.accent_alt = preview.accent_alt.trim().to_ascii_lowercase();
    if !valid_hex_color(&preview.bg) || !valid_hex_color(&preview.accent) {
        return None;
    }
    if !valid_hex_color(&preview.panel) {
        preview.panel = preview.bg.clone();
    }
    if !valid_hex_color(&preview.text) {
        preview.text = preview_text_fallback(&preview.bg).to_string();
    }
    if !valid_hex_color(&preview.accent_alt) {
        preview.accent_alt = preview.accent.clone();
    }
    Some(preview)
}

/// Readable default preview text color for `bg` (a valid `#rgb` or `#rrggbb`
/// color): near-white for dark backgrounds, dark slate for light ones, so a
/// light theme preview without an explicit `text` does not put near-white text
/// on a light card.
fn preview_text_fallback(bg: &str) -> &'static str {
    let hex = bg.trim_start_matches('#');
    let expanded: String = if hex.len() == 3 {
        hex.chars().flat_map(|ch| [ch, ch]).collect()
    } else {
        hex.to_string()
    };
    let rgb = u32::from_str_radix(&expanded, 16).unwrap_or(0);
    if crate::palette::relative_luminance(rgb) < 0.4 {
        "#e9eef5"
    } else {
        "#18202b"
    }
}

/// Resolves an entry's `file` against the index URL: absolute `http(s)://`
/// URLs are returned unchanged, anything else is joined to the directory of
/// the index URL. Other schemes, `..` segments and protocol-relative URLs are
/// rejected so a gallery index cannot point the downloader at local files.
pub fn resolve_theme_url(index_url: &str, file: &str) -> Result<String, String> {
    let file = file.trim();
    if file.is_empty() {
        return Err("테마 파일 경로가 비어 있습니다".to_string());
    }
    if file.contains(char::is_whitespace) {
        return Err(format!("테마 파일 URL에 공백이 있습니다: '{file}'"));
    }
    let lower = file.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(file.to_string());
    }
    if file.contains("://") || file.starts_with("//") {
        return Err(format!("지원하지 않는 테마 파일 URL입니다: '{file}'"));
    }
    if file.starts_with('/') || file.starts_with('\\') || file.contains('\\') {
        return Err(format!("테마 파일 경로는 상대 경로여야 합니다: '{file}'"));
    }
    let index_lower = index_url.to_ascii_lowercase();
    if !index_lower.starts_with("http://") && !index_lower.starts_with("https://") {
        return Err(format!("인덱스 URL이 http(s)가 아닙니다: '{index_url}'"));
    }
    let (head, _) = index_url
        .rsplit_once('/')
        .ok_or_else(|| format!("인덱스 URL에서 기준 경로를 찾지 못했습니다: '{index_url}'"))?;
    let head_lower = head.to_ascii_lowercase();
    let scheme_len = if head_lower.starts_with("https://") {
        "https://".len()
    } else if head_lower.starts_with("http://") {
        "http://".len()
    } else {
        return Err(format!("인덱스 URL에 호스트가 없습니다: '{index_url}'"));
    };
    if head.len() <= scheme_len {
        return Err(format!("인덱스 URL에 호스트가 없습니다: '{index_url}'"));
    }
    let relative = file.strip_prefix("./").unwrap_or(file);
    for segment in relative.split('/') {
        if segment == ".." || segment == "." {
            return Err(format!(
                "테마 파일 경로에 '..' 세그먼트를 쓸 수 없습니다: '{file}'"
            ));
        }
    }
    Ok(format!("{head}/{relative}"))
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
    fs::rename(&tmp, path)
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
        .map_err(|error| format!("파일을 교체할 수 없습니다 ({}): {error}", path.display()))
}

/// Writes the cached index (`<config>/theme-gallery/index.json`) together
/// with the URL it was fetched from.
pub fn save_cached_index(
    themes_dir: &Path,
    url: &str,
    index: &ThemeIndex,
    fetched_at: u64,
) -> Result<(), String> {
    let payload = CachedIndex {
        url: url.to_string(),
        fetched_at,
        index: index.clone(),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|error| format!("캐시 인덱스 직렬화 실패: {error}"))?;
    let path = cache_dir(themes_dir).join("index.json");
    write_atomic(&path, json.as_bytes())
}

/// Loads the cached index when it was fetched from the same URL.
pub fn load_cached_index(themes_dir: &Path, url: &str) -> Result<(ThemeIndex, u64), String> {
    let path = cache_dir(themes_dir).join("index.json");
    let raw = fs::read_to_string(&path)
        .map_err(|error| format!("캐시된 인덱스가 없습니다 ({}): {error}", path.display()))?;
    let payload: CachedIndex =
        serde_json::from_str(&raw).map_err(|error| format!("캐시된 인덱스 파싱 실패: {error}"))?;
    if payload.url != url {
        return Err(format!("캐시된 인덱스는 다른 URL용입니다: {}", payload.url));
    }
    let normalized = parse_index(
        &serde_json::to_string(&payload.index)
            .map_err(|error| format!("캐시된 인덱스 직렬화 실패: {error}"))?,
    )?;
    Ok((normalized, payload.fetched_at))
}

/// Error text returned when the user cancels a remote request (see
/// [`is_cancelled_error`]). The UI shows a neutral notice instead of a red
/// error and the index fetch does not fall back to the offline cache.
pub const CANCELLED_ERROR: &str = "요청이 취소되었습니다";

/// Whether `error` came from a user cancellation of a remote request.
pub fn is_cancelled_error(error: &str) -> bool {
    error.starts_with(CANCELLED_ERROR)
}

/// Fetches `url`, validates it, caches it, and falls back to the cached index
/// for the same URL when the network fetch or validation fails.
#[allow(dead_code)]
pub fn fetch_index(url: &str, themes_dir: &Path) -> Result<IndexFetch, String> {
    fetch_index_cancellable(url, themes_dir, None)
}

/// Like [`fetch_index`], but abortable: once `cancel` is set the transfer
/// stops between socket reads and returns an [`is_cancelled_error`] error
/// (never the cached index, so a cancelled refresh leaves the previous state).
pub fn fetch_index_cancellable(
    url: &str,
    themes_dir: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<IndexFetch, String> {
    let fetched = http_get_cancellable(url, MAX_INDEX_BYTES, cancel).and_then(|bytes| {
        let text = String::from_utf8(bytes)
            .map_err(|_| "원격 인덱스가 UTF-8 텍스트가 아닙니다".to_string())?;
        parse_index(&text)
    });
    match fetched {
        Ok(index) => {
            let _ = save_cached_index(themes_dir, url, &index, now_unix());
            Ok(IndexFetch {
                index,
                from_cache: false,
                warning: None,
            })
        }
        Err(error) if is_cancelled_error(&error) => Err(error),
        Err(error) => match load_cached_index(themes_dir, url) {
            Ok((index, fetched_at)) => Ok(IndexFetch {
                index,
                from_cache: true,
                warning: Some(format!("{error} · 캐시 시각 {fetched_at}")),
            }),
            Err(_) => Err(format!("원격 인덱스를 불러오지 못했습니다: {error}")),
        },
    }
}

/// Downloads the theme file for `entry` plus any bundled fonts it lists,
/// validates everything, and installs `<themes_dir>/<id>.json` together with
/// `<themes_dir>/<id>/fonts/<name>` after SHA-256 (when supplied) and theme
/// schema validation. Fonts are fetched and verified first, so a failed font
/// download or hash mismatch leaves the previously installed theme untouched.
#[allow(dead_code)]
pub fn download_theme(
    index_url: &str,
    entry: &RemoteThemeEntry,
    themes_dir: &Path,
) -> Result<InstalledTheme, String> {
    download_theme_cancellable(index_url, entry, themes_dir, None, OverwritePolicy::Refuse)
}

/// Like [`download_theme`], but abortable: `cancel` is checked before and
/// during each transfer and nothing is written when cancelled (the error
/// starts with [`CANCELLED_ERROR`]). With [`OverwritePolicy::Refuse`] an
/// existing unmanaged local copy (`unmanaged_theme_conflict`) aborts before
/// any transfer and is checked again just before writing, so a file created
/// while the download was in flight is not replaced either.
pub fn download_theme_cancellable(
    index_url: &str,
    entry: &RemoteThemeEntry,
    themes_dir: &Path,
    cancel: Option<&AtomicBool>,
    overwrite: OverwritePolicy,
) -> Result<InstalledTheme, String> {
    if overwrite == OverwritePolicy::Refuse {
        refuse_unmanaged_theme_overwrite(themes_dir, &entry.id)?;
    }
    let url = resolve_theme_url(index_url, &entry.file)?;
    let bytes = http_get_cancellable(&url, MAX_THEME_BYTES, cancel)?;
    // Fail fast on an invalid theme before spending bandwidth on its fonts.
    check_theme_bytes(&entry.id, &entry.sha256, &bytes)?;
    let fonts = download_theme_fonts(index_url, entry, cancel)?;
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(CANCELLED_ERROR.to_string());
    }
    if overwrite == OverwritePolicy::Refuse {
        refuse_unmanaged_theme_overwrite(themes_dir, &entry.id)?;
    }
    install_theme_bytes_with_fonts(&entry.id, &entry.sha256, &bytes, &fonts, themes_dir)
}

/// Downloads and hash-checks the bundled fonts of `entry`, in index order.
fn download_theme_fonts(
    index_url: &str,
    entry: &RemoteThemeEntry,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut downloaded = Vec::with_capacity(entry.fonts.len());
    let mut total: u64 = 0;
    for font in &entry.fonts {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(CANCELLED_ERROR.to_string());
        }
        let name = font_file_name(&font.file)
            .ok_or_else(|| format!("번들 폰트 파일 이름이 올바르지 않습니다: '{}'", font.file))?;
        let url = resolve_theme_url(index_url, &font.file)
            .map_err(|error| format!("번들 폰트 {name}: {error}"))?;
        let bytes = http_get_cancellable(&url, MAX_BUNDLE_FONT_BYTES as usize, cancel)
            .map_err(|error| format!("번들 폰트 {name} 다운로드 실패: {error}"))?;
        if bytes.is_empty() {
            return Err(format!("번들 폰트 {name}이(가) 비어 있습니다"));
        }
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_BUNDLE_TOTAL_BYTES {
            return Err(format!(
                "번들 폰트 전체 크기가 너무 큽니다 ({total}바이트 > 최대 {MAX_BUNDLE_TOTAL_BYTES}바이트)"
            ));
        }
        if !font.sha256.is_empty() {
            let actual = sha256_hex(&bytes);
            if !actual.eq_ignore_ascii_case(&font.sha256) {
                return Err(format!(
                    "번들 폰트 {name} 해시가 인덱스와 다릅니다: 받음 {}… · 기대 {}…",
                    &actual[..12],
                    &font.sha256[..font.sha256.len().min(12)]
                ));
            }
        }
        downloaded.push((name, bytes));
    }
    Ok(downloaded)
}

/// Validates theme bytes (id, UTF-8, SHA-256 when `expected_sha256` is
/// non-empty, Momsory theme schema) and returns the parsed palette and hash.
fn check_theme_bytes(
    id: &str,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<(crate::palette::Palette, String), String> {
    if !valid_theme_id(id) {
        return Err(format!("테마 id가 올바르지 않습니다: '{id}'"));
    }
    if is_builtin_theme(id) {
        return Err(format!("내장 테마 id로는 설치할 수 없습니다: {id}"));
    }
    let actual = sha256_hex(bytes);
    if !expected_sha256.is_empty() && !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "테마 파일 해시가 인덱스와 다릅니다: 받음 {}… · 기대 {}…",
            &actual[..12],
            &expected_sha256[..expected_sha256.len().min(12)]
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "테마 파일이 UTF-8 텍스트가 아닙니다".to_string())?;
    let theme =
        validate_theme_file(text, id).map_err(|error| format!("테마 JSON 검증 실패: {error}"))?;
    Ok((theme, actual))
}

/// Validates downloaded theme bytes (UTF-8, SHA-256 when `expected_sha256` is
/// non-empty, Momsory theme schema) and writes `<themes_dir>/<id>.json`.
/// A stale `<themes_dir>/<id>/` font bundle from an earlier install is removed
/// because the theme no longer declares bundled fonts.
#[allow(dead_code)]
pub fn install_theme_bytes(
    id: &str,
    expected_sha256: &str,
    bytes: &[u8],
    themes_dir: &Path,
) -> Result<InstalledTheme, String> {
    install_theme_bytes_with_fonts(id, expected_sha256, bytes, &[], themes_dir)
}

/// Like [`install_theme_bytes`], plus bundled font files written to
/// `<themes_dir>/<id>/fonts/<name>`. All inputs are validated before the
/// first write: file names must be plain `*.ttf` / `*.otf` / `*.woff2` /
/// `*.woff` names, unique case-insensitively, non-empty, within the bundle
/// size limits. Stale font
/// files from a previous bundle are removed; a failed font write removes the
/// files written so far and leaves the theme JSON untouched.
pub fn install_theme_bytes_with_fonts(
    id: &str,
    expected_sha256: &str,
    bytes: &[u8],
    fonts: &[(String, Vec<u8>)],
    themes_dir: &Path,
) -> Result<InstalledTheme, String> {
    let (theme, actual) = check_theme_bytes(id, expected_sha256, bytes)?;
    if fonts.len() > MAX_BUNDLE_FONTS {
        return Err(format!(
            "번들 폰트가 너무 많습니다 ({}개 > 최대 {MAX_BUNDLE_FONTS}개)",
            fonts.len()
        ));
    }
    let mut seen = BTreeSet::new();
    let mut total: u64 = 0;
    for (name, data) in fonts {
        if !is_bundle_font_file(name) {
            return Err(format!("번들 폰트 파일 이름이 올바르지 않습니다: '{name}'"));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("번들 폰트 파일 이름이 중복됩니다: {name}"));
        }
        if data.is_empty() {
            return Err(format!("번들 폰트 {name}이(가) 비어 있습니다"));
        }
        if data.len() as u64 > MAX_BUNDLE_FONT_BYTES {
            return Err(format!(
                "번들 폰트 {name}이(가) 너무 큽니다 ({}바이트 > 최대 {MAX_BUNDLE_FONT_BYTES}바이트)",
                data.len()
            ));
        }
        total = total.saturating_add(data.len() as u64);
        if total > MAX_BUNDLE_TOTAL_BYTES {
            return Err(format!(
                "번들 폰트 전체 크기가 너무 큽니다 ({total}바이트 > 최대 {MAX_BUNDLE_TOTAL_BYTES}바이트)"
            ));
        }
    }
    let bundle_dir = themes_dir.join(id);
    let fonts_dir = bundle_fonts_dir(themes_dir, id);
    // A hand-made bundle theme folder `<id>/theme.json` owns its id. Refuse
    // instead of writing `<id>.json` (which shadows the folder) or deleting
    // the folder as a "stale font bundle" when the remote theme has no fonts.
    if crate::palette::is_bundle_theme_dir(themes_dir, id) {
        return Err(format!(
            "같은 id의 번들 테마 폴더가 이미 있습니다: {id} ({}) — 설치하려면 먼저 폴더를 옮기거나 삭제하세요",
            bundle_dir.display()
        ));
    }
    if fonts.is_empty() {
        // No bundled fonts in this install: drop a stale bundle folder.
        if bundle_dir.is_dir() {
            fs::remove_dir_all(&bundle_dir).map_err(|error| {
                format!(
                    "이전 번들 폰트 폴더를 지우지 못했습니다 ({}): {error}",
                    bundle_dir.display()
                )
            })?;
        }
    } else {
        fs::create_dir_all(&fonts_dir)
            .map_err(|error| format!("번들 폰트 폴더를 만들 수 없습니다: {error}"))?;
        // Remove fonts from a previous bundle that the new one no longer lists.
        if let Ok(entries) = fs::read_dir(&fonts_dir) {
            for entry in entries.filter_map(Result::ok) {
                let existing = entry.file_name();
                let existing = existing.to_string_lossy();
                let keep = fonts.iter().any(|(name, _)| name == existing.as_ref());
                if !keep && is_bundle_font_file(&existing) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let mut written: Vec<PathBuf> = Vec::with_capacity(fonts.len());
        for (name, data) in fonts {
            let path = fonts_dir.join(name);
            if let Err(error) = write_atomic(&path, data) {
                for path in &written {
                    let _ = fs::remove_file(path);
                }
                return Err(format!(
                    "번들 폰트 {name}을(를) 저장하지 못했습니다: {error}"
                ));
            }
            written.push(path);
        }
    }
    let path = themes_dir.join(format!("{id}.json"));
    if let Err(error) = write_atomic(&path, bytes) {
        if !fonts.is_empty() {
            let _ = fs::remove_dir_all(&bundle_dir);
        }
        return Err(error);
    }
    Ok(InstalledTheme {
        id: id.to_string(),
        name: theme.name.to_string(),
        path,
        bytes: bytes.len(),
        sha256: actual,
        fonts: fonts.len(),
    })
}

/// HTTP(S) response returned by [`http_get_response`]: status code, reason
/// phrase and body, with any HTTP status accepted (including 4xx/5xx bodies).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    pub body: Vec<u8>,
}

/// HTTP(S) GET with a body size cap. Uses WinHTTP on Windows.
pub fn http_get(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    http_get_cancellable(url, max_bytes, None)
}

/// Like [`http_get`], but returns the status code, reason phrase and body for
/// any HTTP status instead of failing on non-200 (the visualizer `fetch`
/// shim needs 404 bodies); transport errors, size-cap violations and a
/// non-Windows build still return `Err`.
pub fn http_get_response(url: &str, max_bytes: usize) -> Result<HttpResponse, String> {
    #[cfg(windows)]
    {
        winhttp_get(url, max_bytes, None, true)
    }
    #[cfg(not(windows))]
    {
        let _ = (url, max_bytes);
        Err("원격 테마 갤러리는 Windows(WinHTTP)에서만 지원합니다".to_string())
    }
}

/// Like [`http_get`], but cooperative-cancellable: when `cancel` becomes true
/// the transfer stops at the next check (before connecting, before sending,
/// after the response headers and before every body read) and returns an
/// error starting with [`CANCELLED_ERROR`]. A single blocking WinHTTP call can
/// still wait for the configured timeout (2.5–6 s) before noticing.
pub fn http_get_cancellable(
    url: &str,
    max_bytes: usize,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        winhttp_get(url, max_bytes, cancel, false).map(|response| response.body)
    }
    #[cfg(not(windows))]
    {
        let _ = (url, max_bytes, cancel);
        Err("원격 테마 갤러리는 Windows(WinHTTP)에서만 지원합니다".to_string())
    }
}

#[cfg(windows)]
fn query_status_text(request: *mut std::ffi::c_void) -> String {
    use windows_sys::Win32::Networking::WinHttp::{WINHTTP_QUERY_STATUS_TEXT, WinHttpQueryHeaders};
    let mut buffer = [0u16; 128];
    let mut len = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_TEXT,
            std::ptr::null(),
            buffer.as_mut_ptr() as *mut std::ffi::c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return String::new();
    }
    let chars = (len as usize / std::mem::size_of::<u16>()).min(buffer.len());
    let end = buffer[..chars]
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(chars);
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(windows)]
fn winhttp_get(
    url: &str,
    max_bytes: usize,
    cancel: Option<&AtomicBool>,
    keep_error_bodies: bool,
) -> Result<HttpResponse, String> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
    use std::ffi::c_void;
    use windows_sys::Win32::Networking::WinHttp::{
        URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
        WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetOption, WinHttpSetTimeouts,
    };

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(format!("지원하지 않는 URL입니다: {url}"));
    }
    let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let mut parts: URL_COMPONENTS = unsafe { std::mem::zeroed() };
    parts.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
    parts.dwSchemeLength = u32::MAX;
    parts.dwHostNameLength = u32::MAX;
    parts.dwUrlPathLength = u32::MAX;
    parts.dwExtraInfoLength = u32::MAX;
    if unsafe { WinHttpCrackUrl(url_w.as_ptr(), 0, 0, &mut parts) } == 0 {
        return Err(format!("URL을 해석할 수 없습니다: {url}"));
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
        return Err(format!("URL에 호스트가 없습니다: {url}"));
    }
    let secure = scheme.eq_ignore_ascii_case("https");
    let port = if parts.nPort != 0 {
        parts.nPort
    } else if secure {
        443
    } else {
        80
    };

    let agent: Vec<u16> = "momsory-gpui-theme-gallery/0.1\0".encode_utf16().collect();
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
        return Err("WinHTTP 세션을 열 수 없습니다".to_string());
    }
    let session = Handle(session);
    // Follow HTTP redirects (GitHub Pages / raw content redirects).
    let redirect_policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    unsafe {
        WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            &redirect_policy as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        WinHttpSetTimeouts(session.0, 2500, 3000, 3000, 6000);
    }

    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let connection = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    if connection.is_null() {
        return Err(format!("서버에 연결할 수 없습니다: {host}:{port}"));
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
        return Err("WinHTTP 요청을 만들 수 없습니다".to_string());
    }
    let request = Handle(request);
    if cancelled() {
        return Err(CANCELLED_ERROR.to_string());
    }

    let sent =
        unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) };
    if sent == 0 {
        return Err(format!("요청을 보내지 못했습니다: {url}"));
    }
    if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(format!("응답을 받지 못했습니다: {url}"));
    }
    if cancelled() {
        return Err(CANCELLED_ERROR.to_string());
    }

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let status_ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut status_len,
            std::ptr::null_mut(),
        )
    };
    if status_ok == 0 {
        return Err(format!("HTTP 상태를 읽지 못했습니다: {url}"));
    }
    let status_text = if keep_error_bodies {
        query_status_text(request.0)
    } else {
        String::new()
    };
    if !keep_error_bodies && status != 200 {
        return Err(format!("HTTP {status}: {url}"));
    }

    let mut body = Vec::new();
    loop {
        if cancelled() {
            return Err(CANCELLED_ERROR.to_string());
        }
        let mut available: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(request.0, &mut available) } == 0 {
            if cancelled() {
                return Err(CANCELLED_ERROR.to_string());
            }
            return Err(format!("응답 데이터를 확인하지 못했습니다: {url}"));
        }
        if available == 0 {
            break;
        }
        if cancelled() {
            return Err(CANCELLED_ERROR.to_string());
        }
        let chunk_len = available.min(16 * 1024) as usize;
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
            return Err(format!("응답을 읽지 못했습니다: {url}"));
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > max_bytes {
            return Err(format!(
                "응답이 너무 큽니다 ({}바이트 초과): {url}",
                max_bytes
            ));
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }
    Ok(HttpResponse {
        status: status as u16,
        status_text,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        InstalledThemeMeta, MAX_INDEX_BYTES, MAX_REVOKED_THEMES, RemoteThemeEntry,
        ThemeInstallState, cache_dir, download_theme, fetch_index, forget_installed,
        install_theme_bytes, install_theme_bytes_with_fonts, installed_meta_path,
        load_cached_index, load_installed, parse_index, prune_installed, record_installed,
        resolve_index_url, resolve_theme_url, save_cached_index, sha256_hex, theme_install_state,
        valid_theme_id,
    };
    use crate::palette::{is_builtin_theme, load_themes};
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const THEME_A: &str = r##"{
  "momsory": "theme",
  "version": 1,
  "name": "Aurora Dusk",
  "author": "tester",
  "about": "Remote gallery fixture theme.",
  "tags": ["dark", "aurora"],
  "mode": "dark",
  "colors": { "bg": "#0d1117", "panel": "#161b22", "text": "#e6edf3", "accent": "#39d353" }
}"##;

    const THEME_B: &str = r##"{
  "momsory": "theme",
  "version": 1,
  "name": "Broken Hash",
  "colors": { "bg": "#101010", "panel": "#181818", "text": "#f0f0f0", "accent": "#ff5555" }
}"##;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "momsory-remote-themes-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("themes")).expect("temp themes dir");
        dir
    }

    fn spawn_gallery_server(index_json: String) -> String {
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
                        "/themes/aurora-dusk.json" => ("200 OK", THEME_A.as_bytes().to_vec()),
                        "/themes/bad-sha.json" => ("200 OK", THEME_B.as_bytes().to_vec()),
                        _ => ("404 Not Found", b"not found".to_vec()),
                    }
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/index.json")
    }

    fn gallery_index_json() -> String {
        let sha = sha256_hex(THEME_A.as_bytes());
        format!(
            r#"{{
  "version": 1,
  "name": "Momsory Themes (test)",
  "updated": "2026-12-27",
  "themes": [
    {{ "id": "aurora-dusk", "name": "Aurora Dusk", "author": "tester", "about": "초록 오로라", "tags": ["dark", "aurora"], "mode": "dark", "version": "1.0.0", "file": "themes/aurora-dusk.json", "sha256": "{sha}" }},
    {{ "id": "bad-sha", "name": "Broken Hash", "file": "themes/bad-sha.json", "sha256": "{}" }},
    {{ "id": "missing-theme", "name": "Missing Theme", "file": "themes/missing.json" }}
  ]
}}"#,
            "0".repeat(64)
        )
    }

    #[test]
    fn index_url_prefers_environment_override() {
        // This test only mutates its own process env var and restores it.
        let previous = std::env::var(super::THEME_INDEX_ENV).ok();
        unsafe {
            std::env::remove_var(super::THEME_INDEX_ENV);
            assert_eq!(resolve_index_url(), super::DEFAULT_THEME_INDEX_URL);
            std::env::set_var(super::THEME_INDEX_ENV, "  http://127.0.0.1:9/index.json ");
            assert_eq!(resolve_index_url(), "http://127.0.0.1:9/index.json");
            std::env::set_var(super::THEME_INDEX_ENV, "   ");
            assert_eq!(resolve_index_url(), super::DEFAULT_THEME_INDEX_URL);
            if let Some(previous) = previous {
                std::env::set_var(super::THEME_INDEX_ENV, previous);
            }
        }
    }

    #[test]
    fn theme_ids_follow_the_kebab_rule() {
        assert!(valid_theme_id("aurora-dusk"));
        assert!(valid_theme_id("ab"));
        assert!(!valid_theme_id("a"));
        assert!(!valid_theme_id("Aurora-Dusk"));
        assert!(!valid_theme_id("-aurora"));
        assert!(!valid_theme_id("aurora-"));
        assert!(!valid_theme_id("aurora--dusk"));
        assert!(!valid_theme_id("aurora_dusk"));
        assert!(!valid_theme_id(&"a".repeat(65)));
    }

    #[test]
    fn parse_index_normalizes_entries_and_rejects_invalid_ones() {
        let parsed = parse_index(&gallery_index_json()).expect("valid index");
        // A UTF-8 BOM (Notepad/PowerShell-saved index) is tolerated.
        let bom = parse_index(&format!("\u{feff}{}", gallery_index_json())).expect("BOM index");
        assert_eq!(bom.themes.len(), parsed.themes.len());
        assert_eq!(bom.name, parsed.name);
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.themes.len(), 3);
        assert_eq!(parsed.themes[0].id, "aurora-dusk");
        assert_eq!(parsed.themes[1].name, "Broken Hash");
        assert_eq!(parsed.themes[1].sha256, "0".repeat(64));
        // `description` is accepted as an alias for `about`; empty names fall back to the id.
        let aliased = parse_index(
            r#"{"themes":[{"id":"soft-sky","description":"하늘 테마","file":"soft-sky.json"}]}"#,
        )
        .expect("aliased index");
        assert_eq!(aliased.version, 1);
        assert_eq!(aliased.name, "Momsory Themes");
        assert_eq!(aliased.themes[0].about, "하늘 테마");
        assert_eq!(aliased.themes[0].name, "soft-sky");

        assert!(parse_index("not json").is_err());
        assert!(
            parse_index(r#"{"version":2,"themes":[]}"#)
                .unwrap_err()
                .contains("버전")
        );
        assert!(
            parse_index(r#"{"themes":[{"id":"Bad_ID","file":"a.json"}]}"#)
                .unwrap_err()
                .contains("id")
        );
        assert!(
            parse_index(&format!(
                r#"{{"themes":[{{"id":"midnight-studio","file":"a.json"}}]}}"#
            ))
            .unwrap_err()
            .contains("내장")
        );
        assert!(parse_index(
            r#"{"themes":[{"id":"one-theme","file":"a.json"},{"id":"one-theme","file":"b.json"}]}"#
        )
        .unwrap_err()
        .contains("중복"));
        assert!(
            parse_index(r#"{"themes":[{"id":"no-file","file":"  "}]}"#)
                .unwrap_err()
                .contains("file")
        );
        assert!(
            parse_index(r#"{"themes":[{"id":"bad-sha","file":"a.json","sha256":"xyz"}]}"#)
                .unwrap_err()
                .contains("sha256")
        );

        // Optional preview colors: bg + accent are required, the rest is derived.
        let with_preview = parse_index(
            r##"{"themes":[{"id":"glow-theme","file":"glow.json","preview":{"bg":"#101820","accent":"#FFA42B","text":"not-a-color"}}]}"##,
        )
        .expect("preview index");
        let preview = with_preview.themes[0]
            .preview
            .clone()
            .expect("valid preview kept");
        assert_eq!(preview.bg, "#101820");
        assert_eq!(preview.panel, "#101820");
        assert_eq!(preview.accent, "#ffa42b");
        assert_eq!(preview.accent_alt, "#ffa42b");
        assert_eq!(preview.text, "#e9eef5");
        let full_preview = parse_index(
            r##"{"themes":[{"id":"glow-theme","file":"glow.json","preview":{"bg":"#0d1117","panel":"#161b22","text":"#e6edf3","accent":"#39d353","accentAlt":"#2f81f7"}}]}"##,
        )
        .expect("full preview index");
        let preview = full_preview.themes[0].preview.clone().expect("preview");
        assert_eq!(preview.panel, "#161b22");
        assert_eq!(preview.text, "#e6edf3");
        assert_eq!(preview.accent_alt, "#2f81f7");
        // A preview without `text` picks a readable fallback from the
        // background luminance (dark slate on light backgrounds, near-white on
        // dark ones; `#rgb` shorthand is expanded first).
        for (bg, expected_text) in [
            ("#F0EEE6", "#18202b"),
            ("#101820", "#e9eef5"),
            ("#eee", "#18202b"),
            ("#123", "#e9eef5"),
        ] {
            let derived = parse_index(&format!(
                r##"{{"themes":[{{"id":"glow-theme","file":"glow.json","preview":{{"bg":"{bg}","accent":"#8a4b2a"}}}}]}}"##
            ))
            .expect("derived preview index");
            let preview = derived.themes[0].preview.clone().expect("preview");
            assert_eq!(preview.text, expected_text, "bg {bg}");
            assert_eq!(preview.panel, bg.to_ascii_lowercase(), "bg {bg}");
            assert_eq!(preview.accent_alt, "#8a4b2a", "bg {bg}");
        }
        // Invalid/missing required colors simply drop the preview (no error).
        let dropped = parse_index(
            r##"{"themes":[{"id":"no-preview","file":"a.json","preview":{"bg":"#101820","accent":"red"}}]}"##,
        )
        .expect("index with invalid preview");
        assert!(dropped.themes[0].preview.is_none());
        assert!(super::valid_hex_color("#abc"));
        assert!(super::valid_hex_color("#aabbcc"));
        assert!(!super::valid_hex_color("aabbcc"));
        assert!(!super::valid_hex_color("#abcd"));
    }

    #[test]
    fn theme_urls_resolve_relative_and_reject_local_paths() {
        let index = "https://example.test/momsory-themes/index.json";
        assert_eq!(
            resolve_theme_url(index, "themes/aurora-dusk.json").unwrap(),
            "https://example.test/momsory-themes/themes/aurora-dusk.json"
        );
        assert_eq!(
            resolve_theme_url(index, "./themes/aurora-dusk.json").unwrap(),
            "https://example.test/momsory-themes/themes/aurora-dusk.json"
        );
        assert_eq!(
            resolve_theme_url(index, "https://cdn.example.test/a.json").unwrap(),
            "https://cdn.example.test/a.json"
        );
        assert!(resolve_theme_url(index, "file:///C:/secret.json").is_err());
        assert!(resolve_theme_url(index, "//evil.test/a.json").is_err());
        assert!(resolve_theme_url(index, "/abs/a.json").is_err());
        assert!(resolve_theme_url(index, "themes\\a.json").is_err());
        assert!(resolve_theme_url(index, "../a.json").is_err());
        assert!(resolve_theme_url(index, "themes/../a.json").is_err());
        assert!(resolve_theme_url(index, "themes/a b.json").is_err());
        assert!(resolve_theme_url(index, "").is_err());
        assert!(resolve_theme_url("ftp://example.test/index.json", "a.json").is_err());
    }

    #[test]
    fn cache_round_trip_is_scoped_to_the_index_url() {
        let root = temp_dir("cache");
        let themes = root.join("themes");
        assert_eq!(cache_dir(&themes), root.join("theme-gallery"));
        let index = parse_index(&gallery_index_json()).unwrap();
        save_cached_index(&themes, "http://a.test/index.json", &index, 1234).unwrap();
        assert!(root.join("theme-gallery").join("index.json").is_file());
        let (loaded, fetched_at) = load_cached_index(&themes, "http://a.test/index.json").unwrap();
        assert_eq!(fetched_at, 1234);
        assert_eq!(loaded, index);
        assert!(load_cached_index(&themes, "http://b.test/index.json").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn install_theme_bytes_validates_hash_and_schema_atomically() {
        let root = temp_dir("install");
        let themes = root.join("themes");
        let sha = sha256_hex(THEME_A.as_bytes());
        let installed = install_theme_bytes("aurora-dusk", &sha, THEME_A.as_bytes(), &themes)
            .expect("valid theme installs");
        assert_eq!(installed.id, "aurora-dusk");
        assert_eq!(installed.name, "Aurora Dusk");
        assert_eq!(installed.path, themes.join("aurora-dusk.json"));
        assert_eq!(
            fs::read(themes.join("aurora-dusk.json")).unwrap(),
            THEME_A.as_bytes()
        );
        // No temp files are left behind.
        let leftovers: Vec<_> = fs::read_dir(&themes)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        // The normal theme loader picks the installed file up.
        let library = load_themes(Some(&themes));
        assert!(
            library.warnings.is_empty(),
            "warnings: {:?}",
            library.warnings
        );
        assert!(
            library
                .themes
                .iter()
                .any(|theme| theme.id == "aurora-dusk" && theme.name == "Aurora Dusk")
        );

        // Wrong hash / schema / builtin id / bad id leave the folder untouched.
        assert!(
            install_theme_bytes("bad-sha", &"0".repeat(64), THEME_B.as_bytes(), &themes)
                .unwrap_err()
                .contains("해시")
        );
        assert!(!themes.join("bad-sha.json").exists());
        assert!(install_theme_bytes("not-a-theme", "", br#"{"hello":"world"}"#, &themes).is_err());
        assert!(!themes.join("not-a-theme.json").exists());
        assert!(
            install_theme_bytes("midnight-studio", "", THEME_A.as_bytes(), &themes)
                .unwrap_err()
                .contains("내장")
        );
        assert!(install_theme_bytes("Bad_ID", "", THEME_A.as_bytes(), &themes).is_err());
        // A literal CSS color in a theme is invalid (themes are hex-only).
        let bad_color = THEME_A.replace("#39d353", "green");
        assert!(install_theme_bytes("bad-color", "", bad_color.as_bytes(), &themes).is_err());
        assert!(!is_builtin_theme("aurora-dusk"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_index_download_theme_and_offline_cache_fallback() {
        let root = temp_dir("net");
        let themes = root.join("themes");
        let index_url = spawn_gallery_server(gallery_index_json());

        let fetched = fetch_index(&index_url, &themes).expect("index fetch");
        assert!(!fetched.from_cache);
        assert!(fetched.warning.is_none());
        assert_eq!(fetched.index.name, "Momsory Themes (test)");
        assert_eq!(fetched.index.themes.len(), 3);
        assert!(root.join("theme-gallery").join("index.json").is_file());

        let good = &fetched.index.themes[0];
        let installed = download_theme(&index_url, good, &themes).expect("theme download");
        assert_eq!(installed.id, "aurora-dusk");
        assert!(themes.join("aurora-dusk.json").is_file());

        let bad_sha = &fetched.index.themes[1];
        let error = download_theme(&index_url, bad_sha, &themes).unwrap_err();
        assert!(error.contains("해시"), "unexpected error: {error}");
        assert!(!themes.join("bad-sha.json").exists());

        let missing = &fetched.index.themes[2];
        let error = download_theme(&index_url, missing, &themes).unwrap_err();
        assert!(error.contains("404"), "unexpected error: {error}");

        // The test server answers 500 from the 5th request on: same URL falls
        // back to the cached index, another URL has no cache and fails.
        let cached = fetch_index(&index_url, &themes).expect("cached fallback");
        assert!(cached.from_cache);
        assert!(cached.warning.as_deref().is_some_and(|w| w.contains("500")));
        assert_eq!(cached.index, fetched.index);
        let other_url = index_url.replace("/index.json", "/other-index.json");
        let error = fetch_index(&other_url, &themes).unwrap_err();
        assert!(error.contains("500"), "unexpected error: {error}");

        // A connection-refused URL without cache is a clean error too.
        let dead = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .unwrap();
        let dead_url = format!("http://{dead}/index.json");
        assert!(fetch_index(&dead_url, &themes).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remote_download_refuses_unmanaged_local_overwrite_until_allowed() {
        let root = temp_dir("overwrite");
        let themes = root.join("themes");
        fs::create_dir_all(&themes).unwrap();
        let index_url = spawn_gallery_server(gallery_index_json());
        let fetched = fetch_index(&index_url, &themes).expect("index fetch");
        let entry = &fetched.index.themes[0];
        assert_eq!(entry.id, "aurora-dusk");

        // An unmanaged `<id>.json` is refused before any download and stays intact.
        fs::write(themes.join("aurora-dusk.json"), b"local copy").unwrap();
        let error = download_theme(&index_url, entry, &themes).unwrap_err();
        assert!(error.contains("이미 있습니다"), "unexpected error: {error}");
        assert_eq!(
            fs::read(themes.join("aurora-dusk.json")).unwrap(),
            b"local copy"
        );

        // A confirmed overwrite (Allow) replaces it.
        let installed = super::download_theme_cancellable(
            &index_url,
            entry,
            &themes,
            None,
            super::OverwritePolicy::Allow,
        )
        .expect("confirmed overwrite");
        assert_eq!(installed.id, "aurora-dusk");
        assert_ne!(
            fs::read(themes.join("aurora-dusk.json")).unwrap(),
            b"local copy"
        );

        // A gallery-managed theme (install record present) updates without a confirm.
        record_installed(&themes, "aurora-dusk", "1.0.0", "abc").unwrap();
        assert!(!super::unmanaged_theme_conflict(&themes, "aurora-dusk"));
        download_theme(&index_url, entry, &themes).expect("managed update");

        // A non-bundle folder `<id>/` (no theme.json) is unmanaged local data too:
        // Refuse keeps it, Allow replaces the theme and drops the stale folder.
        forget_installed(&themes, "aurora-dusk").unwrap();
        fs::remove_file(themes.join("aurora-dusk.json")).unwrap();
        fs::create_dir_all(themes.join("aurora-dusk").join("fonts")).unwrap();
        fs::write(
            themes.join("aurora-dusk").join("fonts").join("Mine.ttf"),
            b"mine",
        )
        .unwrap();
        let error = download_theme(&index_url, entry, &themes).unwrap_err();
        assert!(error.contains("이미 있습니다"), "unexpected error: {error}");
        assert!(
            themes
                .join("aurora-dusk")
                .join("fonts")
                .join("Mine.ttf")
                .is_file()
        );
        let installed = super::download_theme_cancellable(
            &index_url,
            entry,
            &themes,
            None,
            super::OverwritePolicy::Allow,
        )
        .expect("confirmed folder overwrite");
        assert_eq!(installed.fonts, 0);
        assert!(!themes.join("aurora-dusk").exists());
        assert!(themes.join("aurora-dusk.json").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remote_theme_font_bundles_validate_download_install_and_clean_up() {
        let font_theme = serde_json::json!({
            "momsory": "theme",
            "version": 1,
            "name": "Bundle Dusk",
            "author": "tester",
            "about": "Theme with bundled fonts.",
            "fonts": { "ui": ["Tuffy", "Georgia"], "mono": "Hack" },
            "colors": { "bg": "#0d1117", "panel": "#161b22", "text": "#e6edf3", "accent": "#39d353" }
        })
        .to_string();
        let theme_sha = sha256_hex(font_theme.as_bytes());
        let font_sha = sha256_hex(b"fake-ttf");
        let entry = |id: &str, fonts: serde_json::Value| {
            serde_json::json!({
                "id": id,
                "name": "Bundle Dusk",
                "file": "themes/font-theme.json",
                "sha256": theme_sha,
                "fonts": fonts
            })
        };
        let index_json = serde_json::json!({
            "version": 1,
            "name": "Fonts",
            "themes": [
                entry("font-theme", serde_json::json!([
                    { "file": "fonts/TestSans.ttf", "sha256": font_sha },
                    { "file": "./fonts/TestMono.otf" },
                    { "file": "fonts/TestWeb.woff2" }
                ])),
                entry("bad-font-hash", serde_json::json!([
                    { "file": "fonts/TestSans.ttf", "sha256": "0".repeat(64) }
                ]))
            ]
        })
        .to_string();
        let index = parse_index(&index_json).expect("fonts index parses");
        assert_eq!(index.themes[0].fonts.len(), 3);

        let routes: Arc<std::collections::HashMap<String, Vec<u8>>> = Arc::new(
            [
                ("/themes/font-theme.json", font_theme.clone().into_bytes()),
                ("/fonts/TestSans.ttf", b"fake-ttf".to_vec()),
                ("/fonts/TestMono.otf", b"fake-otf".to_vec()),
                ("/fonts/TestWeb.woff2", b"fake-woff2".to_vec()),
            ]
            .into_iter()
            .map(|(path, body)| (path.to_string(), body))
            .collect(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind font server");
        let addr = listener.local_addr().unwrap();
        let served = routes.clone();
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
                let (status, body) = match served.get(path) {
                    Some(body) => ("200 OK", body.clone()),
                    None => ("404 Not Found", b"not found".to_vec()),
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
        let index_url = format!("http://{addr}/index.json");
        let root = temp_dir("fonts");
        let themes = root.join("themes");

        // Download installs the theme JSON and both bundled fonts.
        let installed =
            download_theme(&index_url, &index.themes[0], &themes).expect("font bundle download");
        assert_eq!(installed.fonts, 3);
        assert_eq!(
            fs::read(themes.join("font-theme.json")).unwrap(),
            font_theme.as_bytes()
        );
        assert_eq!(
            fs::read(themes.join("font-theme").join("fonts").join("TestSans.ttf")).unwrap(),
            b"fake-ttf"
        );
        assert_eq!(
            fs::read(themes.join("font-theme").join("fonts").join("TestMono.otf")).unwrap(),
            b"fake-otf"
        );
        assert_eq!(
            fs::read(
                themes
                    .join("font-theme")
                    .join("fonts")
                    .join("TestWeb.woff2")
            )
            .unwrap(),
            b"fake-woff2"
        );
        let library = load_themes(Some(&themes));
        let bundled = library
            .themes
            .iter()
            .find(|theme| theme.id == "font-theme")
            .expect("installed theme loads");
        assert_eq!(bundled.font_ui_stack, ["Tuffy", "Georgia"]);
        assert_eq!(bundled.font_mono_stack, ["Hack"]);

        // A font whose hash does not match fails before anything is written.
        let error = download_theme(&index_url, &index.themes[1], &themes).unwrap_err();
        assert!(error.contains("해시"), "unexpected error: {error}");
        assert!(!themes.join("bad-font-hash.json").exists());
        assert!(!themes.join("bad-font-hash").exists());

        // Updating to a theme without fonts removes the stale bundle folder.
        let plain = install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &[],
            &themes,
        )
        .expect("plain reinstall");
        assert_eq!(plain.fonts, 0);
        assert!(!themes.join("font-theme").exists());

        // Direct install: fonts written, stale fonts dropped on update, and a
        // failed validation writes nothing (the previous bundle stays intact).
        let one = vec![
            ("A.ttf".to_string(), b"aaa".to_vec()),
            ("B.otf".to_string(), b"bb".to_vec()),
        ];
        let installed = install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &one,
            &themes,
        )
        .expect("install fonts");
        assert_eq!(installed.fonts, 2);
        assert!(
            themes
                .join("font-theme")
                .join("fonts")
                .join("A.ttf")
                .is_file()
        );
        let two = vec![("B.otf".to_string(), b"bb-new".to_vec())];
        install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &two,
            &themes,
        )
        .expect("update fonts");
        let fonts_dir = themes.join("font-theme").join("fonts");
        assert!(!fonts_dir.join("A.ttf").exists(), "stale font removed");
        assert_eq!(fs::read(fonts_dir.join("B.otf")).unwrap(), b"bb-new");
        let bad = vec![
            ("B.otf".to_string(), b"keep-previous".to_vec()),
            ("../evil.ttf".to_string(), b"x".to_vec()),
        ];
        let error = install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &bad,
            &themes,
        )
        .unwrap_err();
        assert!(error.contains("../evil.ttf"), "unexpected error: {error}");
        assert_eq!(
            fs::read(fonts_dir.join("B.otf")).unwrap(),
            b"bb-new",
            "failed validation writes nothing"
        );
        let dup = vec![
            ("B.otf".to_string(), b"1".to_vec()),
            ("b.OTF".to_string(), b"2".to_vec()),
        ];
        let error = install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &dup,
            &themes,
        )
        .unwrap_err();
        assert!(error.contains("중복"), "unexpected error: {error}");
        let empty = vec![("Empty.ttf".to_string(), Vec::new())];
        let error = install_theme_bytes_with_fonts(
            "font-theme",
            &theme_sha,
            font_theme.as_bytes(),
            &empty,
            &themes,
        )
        .unwrap_err();
        assert!(error.contains("비어"), "unexpected error: {error}");

        // A hand-made bundle theme folder `<id>/theme.json` owns its id:
        // installing a remote theme with the same id refuses (both with and
        // without bundled fonts) instead of deleting the folder as a stale
        // font bundle or shadowing it with `<id>.json`.
        let local_bundle = themes.join("hand-bundle");
        fs::create_dir_all(local_bundle.join("fonts")).unwrap();
        fs::write(local_bundle.join("theme.json"), b"{\"local\":true}").unwrap();
        fs::write(local_bundle.join("fonts").join("Mine.ttf"), b"mine").unwrap();
        let bundle_theme = r##"{ "momsory": "theme", "version": 1, "name": "Hand Bundle", "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" } }"##;
        let bundle_sha = sha256_hex(bundle_theme.as_bytes());
        for (label, fonts) in [
            ("plain", Vec::new()),
            ("with-font", vec![("New.ttf".to_string(), b"new".to_vec())]),
        ] {
            let error = install_theme_bytes_with_fonts(
                "hand-bundle",
                &bundle_sha,
                bundle_theme.as_bytes(),
                &fonts,
                &themes,
            )
            .expect_err("bundle folder collision must fail");
            assert!(error.contains("번들 테마 폴더"), "{label}: {error}");
            assert!(error.contains("hand-bundle"), "{label}: {error}");
            assert!(!themes.join("hand-bundle.json").exists(), "{label}");
            assert_eq!(
                fs::read(local_bundle.join("theme.json")).unwrap(),
                b"{\"local\":true}",
                "{label}: bundle theme.json untouched"
            );
            assert_eq!(
                fs::read(local_bundle.join("fonts").join("Mine.ttf")).unwrap(),
                b"mine",
                "{label}: bundle font untouched"
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn index_font_lists_are_validated() {
        let index_with_fonts = |fonts: serde_json::Value| {
            serde_json::json!({
                "version": 1,
                "themes": [{ "id": "font-theme", "file": "themes/t.json", "fonts": fonts }]
            })
            .to_string()
        };
        // Valid: relative + absolute https, optional sha256 (lowercased);
        // WOFF2 and WOFF wrappers are accepted like TTF/OTF.
        let ok = parse_index(&index_with_fonts(serde_json::json!([
            { "file": "fonts/Inter-Regular.ttf", "sha256": "A".repeat(64) },
            { "file": "https://cdn.example/fonts/Mono.otf?raw=1" },
            { "file": "fonts/Inter-Web.woff2" },
            { "file": "https://cdn.example/fonts/Legacy.WOFF?v=2" }
        ])))
        .expect("valid fonts");
        assert_eq!(ok.themes[0].fonts.len(), 4);
        assert_eq!(ok.themes[0].fonts[0].sha256, "a".repeat(64));
        assert!(ok.themes[0].fonts[1].sha256.is_empty());
        assert!(ok.themes[0].fonts[2].sha256.is_empty());
        // Absent fonts list defaults to empty (old indexes stay valid).
        let old = parse_index(
            &serde_json::json!({
                "version": 1,
                "themes": [{ "id": "font-theme", "file": "themes/t.json" }]
            })
            .to_string(),
        )
        .unwrap();
        assert!(old.themes[0].fonts.is_empty());
        let too_many: Vec<_> = (0..9)
            .map(|i| serde_json::json!({ "file": format!("fonts/f{i}.ttf") }))
            .collect();
        let cases: Vec<(serde_json::Value, &str)> = vec![
            (serde_json::json!(too_many), "너무 많습니다"),
            (
                serde_json::json!([{ "file": "fonts/font.eot" }]),
                ".ttf/.otf/.woff/.woff2",
            ),
            (
                serde_json::json!([{ "file": "fonts/font.ttc" }]),
                ".ttf/.otf/.woff/.woff2",
            ),
            (serde_json::json!([{ "file": "fonts/.." }]), "번들 폰트"),
            (serde_json::json!([{ "file": "../fonts/f.ttf" }]), ".."),
            (
                serde_json::json!([{ "file": "ftp://x/f.ttf" }]),
                "지원하지 않는",
            ),
            (serde_json::json!([{ "file": "" }]), "fonts[].file"),
            (
                serde_json::json!([{ "file": "fonts/a.ttf", "sha256": "xyz" }]),
                "sha256",
            ),
            (
                serde_json::json!([{ "file": "fonts/A.ttf" }, { "file": "other/a.ttf" }]),
                "중복",
            ),
        ];
        for (fonts, needle) in cases {
            let error = parse_index(&index_with_fonts(fonts.clone())).unwrap_err();
            assert!(error.contains(needle), "fonts={fonts}: {error}");
        }
    }

    #[test]
    fn download_rejects_oversized_theme_files() {
        // Byte-level guard used by http_get (MAX_THEME_BYTES = 64 KiB) plus
        // ensure the constant is exported for the UI copy.
        assert!(MAX_INDEX_BYTES >= 64 * 1024);
        let big = vec![b' '; super::MAX_THEME_BYTES + 1];
        assert!(
            super::install_theme_bytes(
                "too-big",
                "",
                &big,
                &std::env::temp_dir().join("momsory-unused-theme-dir")
            )
            .is_err()
        );
    }

    #[test]
    fn cancel_stops_theme_index_fetch_and_download_without_cache_fallback() {
        use super::{
            CANCELLED_ERROR, RemoteThemeEntry, download_theme_cancellable, fetch_index_cancellable,
            is_cancelled_error, load_cached_index,
        };
        use std::sync::atomic::AtomicBool;
        // Server that sends headers at once and trickles the body slowly
        // (512 bytes every 40 ms) so a cancel arrives mid-transfer.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow server");
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                thread::spawn(move || {
                    if path == "/fast-index.json" {
                        let body = br#"{"version":1,"name":"Fast","themes":[]}"#;
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                        let _ = stream.flush();
                        return;
                    }
                    let total = 60_000usize;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                    );
                    if stream.write_all(header.as_bytes()).is_err() {
                        return;
                    }
                    let chunk = vec![b' '; 512];
                    for _ in 0..(total / 512) {
                        if stream.write_all(&chunk).is_err() || stream.flush().is_err() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                });
            }
        });
        let root = temp_dir("cancel");
        let themes = root.join("themes");
        let slow_url = format!("http://{addr}/slow-index.json");

        // Control: a normal fetch through the cancellable path still works.
        let fast_url = format!("http://{addr}/fast-index.json");
        let fast = fetch_index_cancellable(&fast_url, &themes, None).expect("fast fetch");
        assert_eq!(fast.index.name, "Fast");
        assert!(!fast.from_cache);

        // Pre-cancelled flag: fails with the marker and caches nothing.
        let cancelled = AtomicBool::new(true);
        let error = fetch_index_cancellable(&slow_url, &themes, Some(&cancelled)).unwrap_err();
        assert_eq!(error, CANCELLED_ERROR);
        assert!(is_cancelled_error(&error));
        assert!(load_cached_index(&themes, &slow_url).is_err());

        // Cancel mid-transfer: prompt cancellation error, no cache fallback.
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_url = slow_url.clone();
        let worker_dir = themes.clone();
        let handle = thread::spawn(move || {
            fetch_index_cancellable(&worker_url, &worker_dir, Some(&worker_cancel))
        });
        thread::sleep(Duration::from_millis(260));
        cancel.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let error = handle.join().expect("worker").unwrap_err();
        assert!(is_cancelled_error(&error), "unexpected error: {error}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "cancel was not prompt"
        );
        assert!(
            load_cached_index(&themes, &slow_url).is_err(),
            "a cancelled fetch is not cached"
        );

        // Theme download cancelled mid-transfer installs nothing.
        let entry = RemoteThemeEntry {
            id: "slow-theme".to_string(),
            name: "Slow".to_string(),
            file: "slow-theme.json".to_string(),
            ..Default::default()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_dir = themes.clone();
        let index_url = format!("http://{addr}/index.json");
        let handle = thread::spawn(move || {
            download_theme_cancellable(
                &index_url,
                &entry,
                &worker_dir,
                Some(&worker_cancel),
                super::OverwritePolicy::Refuse,
            )
        });
        thread::sleep(Duration::from_millis(260));
        cancel.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let error = handle.join().expect("worker").unwrap_err();
        assert_eq!(error, CANCELLED_ERROR);
        assert!(is_cancelled_error(&error));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(
            !themes.join("slow-theme.json").exists(),
            "cancelled download installs nothing"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn index_revoked_ids_validate_and_dedupe() {
        let parsed = parse_index(
            r#"{
                "version": 1,
                "themes": [{ "id": "aurora-dusk", "name": "Aurora Dusk", "file": "aurora-dusk.json" }],
                "revoked": [" Withdrawn-Theme ", "withdrawn-theme", "old-theme"]
            }"#,
        )
        .expect("revoked index");
        assert_eq!(parsed.revoked, ["withdrawn-theme", "old-theme"]);
        assert_eq!(parsed.themes.len(), 1);
        // Missing `revoked` stays empty (older indexes remain valid).
        let plain = parse_index(r#"{"themes":[]}"#).expect("plain index");
        assert!(plain.revoked.is_empty());
        for (bad, needle) in [
            (r#"{"revoked":["Bad_ID"]}"#, "id"),
            (r#"{"revoked":["midnight-studio"]}"#, "내장"),
            (r#"{"revoked":"aurora-dusk"}"#, "JSON"),
        ] {
            let error = parse_index(bad).expect_err(bad);
            assert!(error.contains(needle), "{bad}: {error}");
        }
        let too_many: Vec<String> = (0..=MAX_REVOKED_THEMES)
            .map(|index| format!("\"theme-{index:03}\""))
            .collect();
        let error = parse_index(&format!(r#"{{"revoked":[{}]}}"#, too_many.join(",")))
            .expect_err("too many revoked");
        assert!(error.contains("revoked"), "{error}");
        assert!(error.contains("너무 많습니다"), "{error}");
    }

    #[test]
    fn installed_meta_roundtrip_and_update_state() {
        let root = std::env::temp_dir().join(format!(
            "momsory-theme-installed-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let themes_dir = root.join("themes");
        assert!(load_installed(&themes_dir).is_empty());

        let sha_v1 = "a".repeat(64);
        let map =
            record_installed(&themes_dir, "aurora-dusk", "1.0.0", &sha_v1).expect("record install");
        assert_eq!(map["aurora-dusk"].version, "1.0.0");
        assert_eq!(map["aurora-dusk"].sha256, sha_v1);
        assert!(installed_meta_path(&themes_dir).is_file());
        // A second record merges into the same map and persists both.
        let sha_v2 = "b".repeat(64);
        let map = record_installed(&themes_dir, "night-owl", " 2.0.0 ", &sha_v2.to_uppercase())
            .expect("record second");
        assert_eq!(map.len(), 2);
        assert_eq!(map["night-owl"].version, "2.0.0");
        assert_eq!(map["night-owl"].sha256, sha_v2);
        let loaded = load_installed(&themes_dir);
        assert_eq!(loaded, map);

        // Forgetting one id removes it from disk; forgetting a missing id
        // leaves the file untouched.
        let map = forget_installed(&themes_dir, "aurora-dusk").expect("forget theme");
        assert_eq!(map.len(), 1);
        assert!(!load_installed(&themes_dir).contains_key("aurora-dusk"));
        let before = fs::read(installed_meta_path(&themes_dir)).unwrap();
        let map = forget_installed(&themes_dir, "missing-theme").expect("forget missing");
        assert_eq!(map.len(), 1);
        assert_eq!(fs::read(installed_meta_path(&themes_dir)).unwrap(), before);
        // A forgotten id compares as not installed (the gallery offers the
        // remote copy again), while the still-recorded id keeps its state.
        let forgotten = RemoteThemeEntry {
            id: "aurora-dusk".to_string(),
            version: "1.0.0".to_string(),
            sha256: sha_v1.clone(),
            ..RemoteThemeEntry::default()
        };
        assert_eq!(
            theme_install_state(&forgotten, map.get("aurora-dusk")),
            ThemeInstallState::NotInstalled
        );
        assert_eq!(
            theme_install_state(&forgotten, map.get("night-owl")),
            ThemeInstallState::Installed
        );
        assert_eq!(
            theme_install_state(&forgotten, None),
            ThemeInstallState::NotInstalled
        );

        // Pruning keeps only ids that still exist locally and leaves the file
        // untouched when nothing is dropped.
        let keep_one: std::collections::BTreeSet<String> =
            ["night-owl"].iter().map(|id| id.to_string()).collect();
        let bytes_before = fs::read(installed_meta_path(&themes_dir)).unwrap();
        let (map, removed) = prune_installed(&themes_dir, &keep_one).expect("prune keep");
        assert_eq!(removed, 0);
        assert_eq!(map.len(), 1);
        assert_eq!(
            fs::read(installed_meta_path(&themes_dir)).unwrap(),
            bytes_before
        );
        let (map, removed) =
            prune_installed(&themes_dir, &std::collections::BTreeSet::new()).expect("prune all");
        assert_eq!(removed, 1);
        assert!(map.is_empty());
        assert!(load_installed(&themes_dir).is_empty());

        // Corrupt metadata is ignored (advisory only).
        fs::write(installed_meta_path(&themes_dir), b"{ not json").unwrap();
        assert!(load_installed(&themes_dir).is_empty());

        let entry = RemoteThemeEntry {
            id: "aurora-dusk".to_string(),
            version: "1.2.0".to_string(),
            sha256: sha_v2.clone(),
            ..RemoteThemeEntry::default()
        };
        let installed = InstalledThemeMeta {
            version: "1.0.0".to_string(),
            sha256: sha_v1.clone(),
        };
        assert_eq!(
            theme_install_state(&entry, None),
            ThemeInstallState::NotInstalled
        );
        // Newer index version (numeric-aware 1.2.0 > 1.0.0) → update.
        assert_eq!(
            theme_install_state(&entry, Some(&installed)),
            ThemeInstallState::UpdateAvailable
        );
        // Local version is newer than the index → no update offered.
        let newer_local = InstalledThemeMeta {
            version: "1.10.0".to_string(),
            sha256: installed.sha256.clone(),
        };
        assert_eq!(
            theme_install_state(&entry, Some(&newer_local)),
            ThemeInstallState::Installed
        );
        // Same version, same hash → installed.
        let same = InstalledThemeMeta {
            version: "1.2.0".to_string(),
            sha256: sha_v2.clone(),
        };
        assert_eq!(
            theme_install_state(&entry, Some(&same)),
            ThemeInstallState::Installed
        );
        // Same version, different file hash → update.
        let changed_sha = InstalledThemeMeta {
            version: "1.2.0".to_string(),
            sha256: sha_v1.clone(),
        };
        assert_eq!(
            theme_install_state(&entry, Some(&changed_sha)),
            ThemeInstallState::UpdateAvailable
        );
        // Index without a hash cannot detect same-version changes.
        let no_hash = RemoteThemeEntry {
            sha256: String::new(),
            ..entry.clone()
        };
        assert_eq!(
            theme_install_state(&no_hash, Some(&same)),
            ThemeInstallState::Installed
        );
        let _ = fs::remove_dir_all(&root);
    }
}
