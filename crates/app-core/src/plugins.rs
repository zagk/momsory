//! Plugin discovery for the player.
//!
//! Built-in plugins are embedded (one DSP example WASM + one visualizer JS
//! example + one declarative action plugin + one analog VU meter plugin). User plugins live in
//! `<app config>/plugins/<id>/plugin.json`:
//! - kind "dsp": a WASM module (`wasm` path) loaded into wasmtime
//! - kind "visualizer": a JS file (`entry` path) run in a Web Worker sandbox
//! - kind "action": declarative right-click action (`action`, `menuLabel`)
//! - kind "vumeter": AIMP analog VU meter skins read from `vumeter/` folder
//! Invalid user plugins are skipped silently.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use plugin_host::{
    PluginHost, PluginInstance, BUILTIN_EXAMPLE_MANIFEST, BUILTIN_EXAMPLE_WASM,
};
pub use plugin_host::PluginManifest;
pub use plugin_host::{PluginMay, PluginPlace};
use serde::Serialize;

pub const BUILTIN_VISUALIZER_MANIFEST: &str =
    include_str!("../../../plugins/example-visualizer/plugin.json");
pub const BUILTIN_VISUALIZER_JS: &str =
    include_str!("../../../plugins/example-visualizer/visualizer.js");
pub const BUILTIN_COVER_FINDER_MANIFEST: &str =
    include_str!("../../../plugins/album-cover-finder/plugin.json");
pub const BUILTIN_VUMETER_MANIFEST: &str =
    include_str!("../../../plugins/vumeter/plugin.json");
pub const BUILTIN_THEME_STUDIO_MANIFEST: &str =
    include_str!("../../../plugins/theme-studio/plugin.json");
pub const BUILTIN_THEME_STUDIO_JS: &str = include_str!("../../../plugins/theme-studio/main.js");
pub const ACTION_COVER_FINDER: &str = "cover-finder";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginParamInfo {
    pub id: String,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub step: f32,
    pub unit: Option<String>,
    /// Effective value (stored setting clamped to [min, max], or the default).
    pub value: f32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub kind: String,
    /// Action id for kind "action" (e.g. "cover-finder").
    pub action: Option<String>,
    /// Right-click menu label for kind "action".
    pub menu_label: Option<String>,
    /// Sidebar pages for kind "tool" (empty for other kinds).
    pub places: Vec<PluginPlace>,
    /// Declared capabilities with reasons, e.g. `looks` for theme preview/save.
    pub may: Vec<PluginMay>,
    pub built_in: bool,
    /// DSP: present in the audio chain. Visualizer: active visualizer. Action: enabled tool.
    pub enabled: bool,
    pub params: Vec<PluginParamInfo>,
}

enum Source {
    WasmBuiltin(&'static [u8]),
    WasmFile(PathBuf),
    JsBuiltin(&'static str),
    JsFile(PathBuf),
    Declarative,
}

pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub built_in: bool,
    source: Source,
}

impl DiscoveredPlugin {
    pub fn wasm_bytes(&self) -> Result<Vec<u8>, String> {
        match &self.source {
            Source::WasmBuiltin(bytes) => Ok(bytes.to_vec()),
            Source::WasmFile(path) => fs::read(path)
                .map_err(|error| format!("WASM 파일을 읽을 수 없습니다 ({}): {error}", path.display())),
            _ => Err("DSP 플러그인이 아닙니다".to_string()),
        }
    }

    pub fn js_source(&self) -> Result<String, String> {
        match &self.source {
            Source::JsBuiltin(source) => Ok((*source).to_string()),
            Source::JsFile(path) => fs::read_to_string(path)
                .map_err(|error| format!("시각화 스크립트를 읽을 수 없습니다 ({}): {error}", path.display())),
            _ => Err("시각화 플러그인이 아닙니다".to_string()),
        }
    }
}

pub fn discover_plugins(plugins_dir: Option<&Path>) -> Vec<DiscoveredPlugin> {
    let mut plugins: Vec<DiscoveredPlugin> = Vec::new();

    if let Ok(manifest) = PluginManifest::parse(BUILTIN_EXAMPLE_MANIFEST) {
        plugins.push(DiscoveredPlugin {
            manifest,
            built_in: true,
            source: Source::WasmBuiltin(BUILTIN_EXAMPLE_WASM),
        });
    }
    if let Ok(manifest) = PluginManifest::parse(BUILTIN_VISUALIZER_MANIFEST) {
        plugins.push(DiscoveredPlugin {
            manifest,
            built_in: true,
            source: Source::JsBuiltin(BUILTIN_VISUALIZER_JS),
        });
    }
    if let Ok(manifest) = PluginManifest::parse(BUILTIN_COVER_FINDER_MANIFEST) {
        plugins.push(DiscoveredPlugin {
            manifest,
            built_in: true,
            source: Source::Declarative,
        });
    }
    if let Ok(manifest) = PluginManifest::parse(BUILTIN_VUMETER_MANIFEST) {
        plugins.push(DiscoveredPlugin {
            manifest,
            built_in: true,
            source: Source::Declarative,
        });
    }
    if let Ok(manifest) = PluginManifest::parse(BUILTIN_THEME_STUDIO_MANIFEST) {
        plugins.push(DiscoveredPlugin {
            manifest,
            built_in: true,
            source: Source::JsBuiltin(BUILTIN_THEME_STUDIO_JS),
        });
    }

    if let Some(dir) = plugins_dir {
        if let Ok(entries) = fs::read_dir(dir) {
            let mut user_plugins: Vec<DiscoveredPlugin> = Vec::new();
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(folder_name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if plugins
                    .iter()
                    .any(|plugin| plugin.manifest.id == folder_name)
                {
                    continue;
                }
                let Ok(source) = fs::read_to_string(path.join("plugin.json")) else {
                    continue;
                };
                let Ok(manifest) = PluginManifest::parse(&source) else {
                    continue;
                };
                if manifest.id != folder_name {
                    continue;
                }
                let plugin_source = match manifest.kind.as_str() {
                    "dsp" => {
                        let wasm_path = path.join(&manifest.wasm);
                        if !wasm_path.is_file() {
                            continue;
                        }
                        Source::WasmFile(wasm_path)
                    }
                    "visualizer" | "tool" => {
                        let entry_path = path.join(&manifest.entry);
                        if !entry_path.is_file() {
                            continue;
                        }
                        Source::JsFile(entry_path)
                    }
                    "action" | "vumeter" => Source::Declarative,
                    _ => continue,
                };
                user_plugins.push(DiscoveredPlugin {
                    manifest,
                    built_in: false,
                    source: plugin_source,
                });
            }
            user_plugins.sort_by(|a, b| {
                a.manifest
                    .name
                    .to_lowercase()
                    .cmp(&b.manifest.name.to_lowercase())
                    .then_with(|| a.manifest.id.cmp(&b.manifest.id))
            });
            plugins.extend(user_plugins);
        }
    }

    plugins
}

/// Ids of the built-in plugins (remote/user plugins must not reuse them).
pub fn builtin_plugin_ids() -> Vec<String> {
    [
        BUILTIN_EXAMPLE_MANIFEST,
        BUILTIN_VISUALIZER_MANIFEST,
        BUILTIN_COVER_FINDER_MANIFEST,
        BUILTIN_VUMETER_MANIFEST,
        BUILTIN_THEME_STUDIO_MANIFEST,
    ]
    .iter()
    .filter_map(|source| PluginManifest::parse(source).ok())
    .map(|manifest| manifest.id)
    .collect()
}

/// Kebab-case plugin folder/id rule (2–64 chars, lowercase/digits/`-`, no
/// leading/trailing/double hyphens).
pub fn is_valid_plugin_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
}

/// Safe relative path inside a plugin folder (forward slashes only, no drive /
/// UNC / leading slash, no empty, `.` or `..` segments, no hidden segments, no
/// Windows-reserved characters). Used for downloaded plugin packages.
pub fn is_safe_plugin_path(path: &str) -> bool {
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

/// Validates a downloaded user plugin package (`relative path -> bytes`) and
/// installs it into `<plugins_dir>/<manifest.id>/`, replacing an existing user
/// plugin with the same id. `expected_id` (the gallery index id) must match
/// the manifest id; built-in ids are rejected. Files are written into a
/// staging folder first and swapped in, so a failed write keeps the old
/// plugin intact. Returns the parsed manifest.
pub fn install_user_plugin_files(
    plugins_dir: &Path,
    expected_id: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<PluginManifest, String> {
    if !is_valid_plugin_id(expected_id) {
        return Err(format!("플러그인 id가 올바르지 않습니다: '{expected_id}'"));
    }
    if files.is_empty() || files.len() > 64 {
        return Err("플러그인 패키지에 파일이 없거나 너무 많습니다 (최대 64개)".to_string());
    }
    let mut total = 0usize;
    for (path, bytes) in files {
        if !is_safe_plugin_path(path) {
            return Err(format!(
                "플러그인 패키지에 안전하지 않은 경로가 있습니다: '{path}'"
            ));
        }
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(format!("플러그인 파일이 너무 큽니다 (최대 8 MiB): {path}"));
        }
        total += bytes.len();
    }
    if total > 16 * 1024 * 1024 {
        return Err("플러그인 패키지가 너무 큽니다 (최대 16 MiB)".to_string());
    }
    let manifest_bytes = files
        .get("plugin.json")
        .ok_or_else(|| "플러그인 패키지에 plugin.json이 없습니다".to_string())?;
    let manifest_source = std::str::from_utf8(manifest_bytes)
        .map_err(|_| "plugin.json이 UTF-8 텍스트가 아닙니다".to_string())?;
    let manifest = PluginManifest::parse(manifest_source).map_err(|error| error.0)?;
    if builtin_plugin_ids().iter().any(|id| id == &manifest.id) {
        return Err(format!(
            "내장 플러그인 id로는 설치할 수 없습니다: {}",
            manifest.id
        ));
    }
    if manifest.id != expected_id {
        return Err(format!(
            "갤러리 id({expected_id})와 plugin.json id({})가 다릅니다",
            manifest.id
        ));
    }
    match manifest.kind.as_str() {
        "dsp" => {
            if !files.contains_key(&manifest.wasm) {
                return Err(format!(
                    "DSP 플러그인 패키지에 wasm 파일이 없습니다: {}",
                    manifest.wasm
                ));
            }
        }
        "visualizer" => {
            if !files.contains_key(&manifest.entry) {
                return Err(format!(
                    "시각화 플러그인 패키지에 entry 파일이 없습니다: {}",
                    manifest.entry
                ));
            }
        }
        _ => {}
    }

    fs::create_dir_all(plugins_dir).map_err(|error| {
        format!("플러그인 폴더를 만들 수 없습니다 ({}): {error}", plugins_dir.display())
    })?;
    let pid = std::process::id();
    let staging = plugins_dir.join(format!(".{}.staging-{pid}", manifest.id));
    let target = plugins_dir.join(&manifest.id);
    let backup = plugins_dir.join(format!(".{}.old-{pid}", manifest.id));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }
    let write_files = || -> Result<(), String> {
        fs::create_dir_all(&staging)
            .map_err(|error| format!("플러그인 스테이징 폴더 생성 실패: {error}"))?;
        for (path, bytes) in files {
            let dest = staging.join(path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("플러그인 하위 폴더 생성 실패: {error}"))?;
            }
            fs::write(&dest, bytes)
                .map_err(|error| format!("플러그인 파일 쓰기 실패 ({path}): {error}"))?;
        }
        Ok(())
    };
    if let Err(error) = write_files() {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    let had_old = target.exists();
    if had_old {
        if let Err(error) = fs::rename(&target, &backup) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("기존 플러그인 폴더를 옮기지 못했습니다: {error}"));
        }
    }
    if let Err(error) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        if had_old {
            let _ = fs::rename(&backup, &target);
        }
        return Err(format!("플러그인을 설치하지 못했습니다: {error}"));
    }
    if had_old {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(manifest)
}

/// Removes an installed user plugin folder (`<plugins_dir>/<id>`). Built-in
/// ids and malformed ids are rejected.
pub fn remove_user_plugin_dir(plugins_dir: &Path, id: &str) -> Result<(), String> {
    if builtin_plugin_ids().iter().any(|builtin| builtin == id) {
        return Err(format!("내장 플러그인은 삭제할 수 없습니다: {id}"));
    }
    if !is_valid_plugin_id(id) {
        return Err(format!("플러그인 id가 올바르지 않습니다: '{id}'"));
    }
    let target = plugins_dir.join(id);
    if !target.is_dir() {
        return Err(format!("설치된 사용자 플러그인을 찾을 수 없습니다: {id}"));
    }
    fs::remove_dir_all(&target)
        .map_err(|error| format!("플러그인 폴더를 삭제하지 못했습니다 ({id}): {error}"))
}

pub fn plugin_info(
    plugin: &DiscoveredPlugin,
    enabled: bool,
    stored_params: Option<&BTreeMap<String, f32>>,
) -> PluginInfo {
    let params = plugin
        .manifest
        .params
        .iter()
        .map(|spec| {
            let raw = stored_params
                .and_then(|map| map.get(&spec.id))
                .copied()
                .unwrap_or(spec.default);
            PluginParamInfo {
                id: spec.id.clone(),
                name: spec.name.clone(),
                min: spec.min,
                max: spec.max,
                default: spec.default,
                step: spec.step,
                unit: spec.unit.clone(),
                value: spec.clamp(raw),
            }
        })
        .collect();
    PluginInfo {
        id: plugin.manifest.id.clone(),
        name: plugin.manifest.name.clone(),
        version: plugin.manifest.version.clone(),
        author: plugin.manifest.author.clone(),
        description: plugin.manifest.description.clone(),
        kind: plugin.manifest.kind.clone(),
        action: plugin.manifest.action.clone(),
        menu_label: plugin.manifest.menu_label.clone(),
        places: plugin.manifest.places.clone(),
        may: plugin.manifest.may.clone(),
        built_in: plugin.built_in,
        enabled,
        params,
    }
}

/// Effective parameter values in manifest order (stored setting or default, clamped).
pub fn param_values(plugin: &DiscoveredPlugin, stored: Option<&BTreeMap<String, f32>>) -> Vec<f32> {
    plugin
        .manifest
        .params
        .iter()
        .map(|spec| {
            let raw = stored
                .and_then(|map| map.get(&spec.id))
                .copied()
                .unwrap_or(spec.default);
            spec.clamp(raw)
        })
        .collect()
}

pub fn load_instance(
    host: &PluginHost,
    plugin: &DiscoveredPlugin,
) -> Result<PluginInstance, String> {
    if plugin.manifest.kind != "dsp" {
        return Err(format!("'{}'은(는) DSP 플러그인이 아닙니다", plugin.manifest.name));
    }
    let bytes = plugin.wasm_bytes()?;
    host.instantiate(&bytes)
        .map_err(|error| format!("플러그인 '{}' 로드 실패: {}", plugin.manifest.name, error.0))
}
