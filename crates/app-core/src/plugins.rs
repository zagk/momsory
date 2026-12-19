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
    PluginHost, PluginInstance, PluginManifest, BUILTIN_EXAMPLE_MANIFEST, BUILTIN_EXAMPLE_WASM,
};
use serde::Serialize;

pub const BUILTIN_VISUALIZER_MANIFEST: &str =
    include_str!("../../../plugins/example-visualizer/plugin.json");
pub const BUILTIN_VISUALIZER_JS: &str =
    include_str!("../../../plugins/example-visualizer/visualizer.js");
pub const BUILTIN_COVER_FINDER_MANIFEST: &str =
    include_str!("../../../plugins/album-cover-finder/plugin.json");
pub const BUILTIN_VUMETER_MANIFEST: &str =
    include_str!("../../../plugins/vumeter/plugin.json");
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
                    "visualizer" => {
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
