//! momsory WASM plugin host (ABI v1, core WebAssembly modules via wasmtime).
//!
//! Sandbox model: plugins are compiled as core WASM modules with **zero
//! imports** — no WASI, no filesystem, no network. The host only exposes two
//! f32 buffers (input/output) inside the guest's linear memory and replenishes
//! a fuel budget before every `process` call, so a runaway plugin traps
//! instead of hanging the decoder worker.
//!
//! ABI v1 exports (guest side):
//! - `memory: memory`
//! - `plugin_abi_version() -> i32` (must return 1)
//! - `alloc(size: i32) -> i32` (16-byte aligned pointer, 0 on failure)
//! - `process(in_ptr: i32, out_ptr: i32, frames: i32, channels: i32, sample_rate: f64) -> i32`
//!   (0 = ok; interleaved f32 samples, input and output buffers do not overlap)
//! - optional `set_param(index: i32, value: f32) -> i32` (required when the
//!   manifest declares `params`; index = position in `params`, 0 = ok)

use std::fmt;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use wasmtime::{Config, Engine, Instance, Memory, Module, Store, TypedFunc};

pub const ABI_VERSION: i32 = 1;
const FUEL_PER_BLOCK: u64 = 5_000_000;
const MAX_CHUNK_FRAMES: usize = 1024;

/// Built-in example DSP plugin, compiled from `plugins-src/example-dsp`.
pub const BUILTIN_EXAMPLE_WASM: &[u8] =
    include_bytes!("../../../plugins/example-dsp/plugin.wasm");
pub const BUILTIN_EXAMPLE_MANIFEST: &str =
    include_str!("../../../plugins/example-dsp/plugin.json");

#[derive(Debug, Clone)]
pub struct PluginError(pub String);

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for PluginError {}

impl From<String> for PluginError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

fn default_wasm() -> String {
    "plugin.wasm".to_string()
}

fn default_entry() -> String {
    "visualizer.js".to_string()
}

fn default_step() -> f32 {
    0.05
}

/// A user-adjustable float parameter, declared in plugin.json and pushed to
/// the guest via `set_param(index, value)` (index = position in `params`).
/// A sidebar page a `tool` plugin adds to the app (Glint ``places``):
/// clicking it runs the plugin's JS entry and renders its declarative UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginPlace {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// A capability a plugin asks the user to allow, with a reason shown before
/// enabling it (Glint ``may``). Host-enforced capabilities: ``looks`` (live
/// theme preview + saving themes through the narrow theme API) and ``storage``
/// (a small per-plugin JSON store under `<config>/plugin-storage/`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginMay {
    pub capability: String,
    pub why: String,
}

pub const PLUGIN_CAPABILITIES: [&str; 2] = ["looks", "storage"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginParamSpec {
    pub id: String,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    #[serde(default = "default_step")]
    pub step: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

impl PluginParamSpec {
    pub fn clamp(&self, value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.default
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    pub abi_version: i32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// "dsp" (WASM audio effect), "visualizer" (JS canvas commands in a Worker)
    /// or "action" (declarative context-menu action, e.g. cover-finder).
    pub kind: String,
    /// WASM module path for kind "dsp".
    #[serde(default = "default_wasm")]
    pub wasm: String,
    /// JS entry path for kind "visualizer".
    #[serde(default = "default_entry")]
    pub entry: String,
    /// Built-in action id for kind "action" (currently "cover-finder").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Right-click menu label for kind "action" (defaults to the plugin name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_label: Option<String>,
    /// Sidebar pages for kind "tool" (1–8). Each page runs the plugin's JS
    /// entry and renders a declarative UI in the app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<PluginPlace>,
    /// Capabilities the plugin asks for, each with a reason (``looks`` for
    /// theme preview/save). Shown to the user; enforced by the host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub may: Vec<PluginMay>,
    /// User-adjustable parameters (DSP only).
    #[serde(default)]
    pub params: Vec<PluginParamSpec>,
}

impl PluginManifest {
    pub fn parse(source: &str) -> Result<Self, PluginError> {
        // Tolerate a UTF-8 BOM from hand-edited (Notepad/PowerShell) plugin.json
        // files; serde_json would reject it as a syntax error.
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let manifest: Self = serde_json::from_str(source)
            .map_err(|error| PluginError(format!("plugin.json 형식 오류: {error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), PluginError> {
        if self.abi_version != ABI_VERSION {
            return Err(PluginError(format!(
                "지원하지 않는 abiVersion {} (지원: {ABI_VERSION})",
                self.abi_version
            )));
        }
        if !is_kebab_id(&self.id) {
            return Err(PluginError(
                "플러그인 id는 소문자/숫자/하이픈(2~64자, 하이픈으로 끝나거나 연속 불가)이어야 합니다"
                    .to_string(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(PluginError("플러그인 name이 비어 있습니다".to_string()));
        }
        match self.kind.as_str() {
            "dsp" => {
                if !is_safe_relative_file(&self.wasm) {
                    return Err(PluginError(
                        "wasm 경로는 플러그인 폴더 기준 상대 경로여야 합니다".to_string(),
                    ));
                }
            }
            "visualizer" => {
                if !is_safe_relative_file(&self.entry) {
                    return Err(PluginError(
                        "entry 경로는 플러그인 폴더 기준 상대 경로여야 합니다".to_string(),
                    ));
                }
                if !self.params.is_empty() {
                    return Err(PluginError(
                        "파라미터는 DSP 플러그인에서만 사용할 수 있습니다".to_string(),
                    ));
                }
            }
            "action" => {
                let Some(action) = self.action.as_deref() else {
                    return Err(PluginError(
                        "action 플러그인은 action 필드가 필요합니다".to_string(),
                    ));
                };
                if !is_kebab_id(action) {
                    return Err(PluginError(format!(
                        "action id '{action}'가 올바르지 않습니다 (소문자/숫자/하이픈 2~64자)"
                    )));
                }
                if let Some(label) = self.menu_label.as_deref() {
                    if label.trim().is_empty() {
                        return Err(PluginError(
                            "menuLabel은 비어 있지 않아야 합니다".to_string(),
                        ));
                    }
                }
                if !self.params.is_empty() {
                    return Err(PluginError(
                        "파라미터는 DSP 플러그인에서만 사용할 수 있습니다".to_string(),
                    ));
                }
            }
            "tool" => {
                if !is_safe_relative_file(&self.entry) {
                    return Err(PluginError(
                        "entry 경로는 플러그인 폴더 기준 상대 경로여야 합니다".to_string(),
                    ));
                }
                if !self.params.is_empty() {
                    return Err(PluginError(
                        "파라미터는 DSP 플러그인에서만 사용할 수 있습니다".to_string(),
                    ));
                }
                if self.places.is_empty() {
                    return Err(PluginError(
                        "tool 플러그인은 places를 최소 1개 선언해야 합니다".to_string(),
                    ));
                }
                if self.places.len() > 8 {
                    return Err(PluginError(
                        "places는 최대 8개까지 선언할 수 있습니다".to_string(),
                    ));
                }
                let mut seen_places: Vec<&str> = Vec::new();
                for place in &self.places {
                    if !is_kebab_id(&place.id) {
                        return Err(PluginError(format!(
                            "페이지 id '{}'가 올바르지 않습니다 (소문자/숫자/하이픈, 2~64자)",
                            place.id
                        )));
                    }
                    if seen_places.contains(&place.id.as_str()) {
                        return Err(PluginError(format!("중복된 페이지 id: {}", place.id)));
                    }
                    seen_places.push(&place.id);
                    let label = place.label.trim();
                    if label.is_empty() || label.chars().count() > 40 {
                        return Err(PluginError(format!(
                            "페이지 '{}'의 label은 1~40자여야 합니다",
                            place.id
                        )));
                    }
                    if let Some(icon) = place.icon.as_deref() {
                        if !is_kebab_id(icon) || icon.len() > 24 {
                            return Err(PluginError(format!(
                                "페이지 '{}'의 icon '{}'이(가) 올바르지 않습니다 (소문자/숫자/하이픈, 2~24자)",
                                place.id, icon
                            )));
                        }
                    }
                }
            }
            "vumeter" => {
                if !self.params.is_empty() {
                    return Err(PluginError(
                        "파라미터는 DSP 플러그인에서만 사용할 수 있습니다".to_string(),
                    ));
                }
            }
            other => {
                return Err(PluginError(format!(
                    "지원하지 않는 플러그인 종류 '{other}' (지원: dsp, visualizer, action, vumeter, tool)"
                )));
            }
        }
        if self.kind != "tool" && (!self.places.is_empty() || !self.may.is_empty()) {
            return Err(PluginError(
                "places와 may는 tool 플러그인에서만 선언할 수 있습니다".to_string(),
            ));
        }
        if self.may.len() > 6 {
            return Err(PluginError("may는 최대 6개까지 선언할 수 있습니다".to_string()));
        }
        let mut seen_caps: Vec<&str> = Vec::new();
        for may in &self.may {
            if !PLUGIN_CAPABILITIES.contains(&may.capability.as_str()) {
                return Err(PluginError(format!(
                    "지원하지 않는 권한 '{}' (지원: {})",
                    may.capability,
                    PLUGIN_CAPABILITIES.join(", ")
                )));
            }
            if seen_caps.contains(&may.capability.as_str()) {
                return Err(PluginError(format!("중복된 권한: {}", may.capability)));
            }
            seen_caps.push(&may.capability);
            let why = may.why.trim();
            if why.is_empty() || why.chars().count() > 200 {
                return Err(PluginError(format!(
                    "권한 '{}'의 why는 1~200자여야 합니다",
                    may.capability
                )));
            }
        }
        if self.params.len() > 16 {
            return Err(PluginError(
                "파라미터는 최대 16개까지 선언할 수 있습니다".to_string(),
            ));
        }
        let mut seen_params: Vec<&str> = Vec::new();
        for param in &self.params {
            if !is_kebab_id(&param.id) {
                return Err(PluginError(format!(
                    "파라미터 id '{}'가 올바르지 않습니다 (소문자/숫자/하이픈, 2~64자)",
                    param.id
                )));
            }
            if seen_params.contains(&param.id.as_str()) {
                return Err(PluginError(format!("중복된 파라미터 id: {}", param.id)));
            }
            seen_params.push(&param.id);
            if param.name.trim().is_empty() {
                return Err(PluginError(format!("파라미터 '{}'의 name이 비어 있습니다", param.id)));
            }
            if !param.min.is_finite()
                || !param.max.is_finite()
                || !param.default.is_finite()
                || !param.step.is_finite()
                || param.max <= param.min
            {
                return Err(PluginError(format!(
                    "파라미터 '{}'의 범위(min/max/default/step)가 올바르지 않습니다",
                    param.id
                )));
            }
            if param.step <= 0.0 {
                return Err(PluginError(format!(
                    "파라미터 '{}'의 step은 0보다 커야 합니다",
                    param.id
                )));
            }
            if param.default < param.min || param.default > param.max {
                return Err(PluginError(format!(
                    "파라미터 '{}'의 default가 범위를 벗어났습니다",
                    param.id
                )));
            }
        }
        Ok(())
    }
}

fn is_safe_relative_file(value: &str) -> bool {
    let path = Path::new(value);
    !value.trim().is_empty()
        && !path.is_absolute()
        && !path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
}

fn is_kebab_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 2 || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) || last == b'-' {
        return false;
    }
    !value.contains("--")
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Shared wasmtime engine; compiles and instantiates DSP plugins.
pub struct PluginHost {
    engine: Engine,
}

/// A compiled plugin module, reusable for multiple instances.
#[derive(Clone, Debug)]
pub struct PreparedPlugin {
    module: Module,
}

impl PluginHost {
    pub fn new() -> Result<Self, PluginError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config)
            .map_err(|error| PluginError(format!("wasmtime 엔진 생성 실패: {error}")))?;
        Ok(Self { engine })
    }

    /// Compiles the module and validates its ABI surface (runs only
    /// `plugin_abi_version`, never `process`).
    pub fn compile(&self, wasm: &[u8]) -> Result<PreparedPlugin, PluginError> {
        let module = Module::new(&self.engine, wasm)
            .map_err(|error| PluginError(format!("WASM 모듈 컴파일 실패: {error}")))?;

        let mut store: Store<()> = Store::new(&self.engine, ());
        set_fuel(&mut store, FUEL_PER_BLOCK)?;
        let instance = Instance::new(&mut store, &module, &[])
            .map_err(|error| PluginError(format!("WASM 인스턴스 생성 실패: {error}")))?;

        let version_fn = instance
            .get_typed_func::<(), i32>(&mut store, "plugin_abi_version")
            .map_err(|_| PluginError("WASM에 plugin_abi_version()이 없습니다".to_string()))?;
        let version = version_fn
            .call(&mut store, ())
            .map_err(|error| PluginError(format!("plugin_abi_version 호출 실패: {error}")))?;
        if version != ABI_VERSION {
            return Err(PluginError(format!(
                "플러그인 ABI 버전 불일치 ({version} != {ABI_VERSION})"
            )));
        }
        if instance.get_memory(&mut store, "memory").is_none() {
            return Err(PluginError("WASM에 memory export가 없습니다".to_string()));
        }
        if instance
            .get_typed_func::<i32, i32>(&mut store, "alloc")
            .is_err()
        {
            return Err(PluginError("WASM에 alloc(i32) -> i32가 없습니다".to_string()));
        }
        if instance
            .get_typed_func::<(i32, i32, i32, i32, f64), i32>(&mut store, "process")
            .is_err()
        {
            return Err(PluginError(
                "WASM에 process(i32, i32, i32, i32, f64) -> i32가 없습니다".to_string(),
            ));
        }

        Ok(PreparedPlugin { module })
    }

    pub fn instantiate(&self, wasm: &[u8]) -> Result<PluginInstance, PluginError> {
        let prepared = self.compile(wasm)?;
        self.instantiate_prepared(&prepared)
    }

    pub fn instantiate_prepared(
        &self,
        prepared: &PreparedPlugin,
    ) -> Result<PluginInstance, PluginError> {
        let mut store: Store<()> = Store::new(&self.engine, ());
        set_fuel(&mut store, FUEL_PER_BLOCK)?;
        let instance = Instance::new(&mut store, &prepared.module, &[])
            .map_err(|error| PluginError(format!("WASM 인스턴스 생성 실패: {error}")))?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError("WASM에 memory export가 없습니다".to_string()))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&mut store, "alloc")
            .map_err(|_| PluginError("WASM에 alloc(i32) -> i32가 없습니다".to_string()))?;
        let process = instance
            .get_typed_func::<(i32, i32, i32, i32, f64), i32>(&mut store, "process")
            .map_err(|_| {
                PluginError("WASM에 process(i32, i32, i32, i32, f64) -> i32가 없습니다".to_string())
            })?;
        let set_param = instance
            .get_typed_func::<(i32, f32), i32>(&mut store, "set_param")
            .ok();
        let mut plugin = PluginInstance {
            store,
            memory,
            alloc,
            process,
            set_param,
            in_ptr: 0,
            out_ptr: 0,
            in_bytes: Vec::new(),
            frames_capacity: 0,
            failed: None,
        };
        plugin.allocate_buffers(MAX_CHUNK_FRAMES)?;
        Ok(plugin)
    }
}

fn set_fuel(store: &mut Store<()>, fuel: u64) -> Result<(), PluginError> {
    store
        .set_fuel(fuel)
        .map_err(|error| PluginError(format!("연료(fuel) 설정 실패: {error}")))
}

/// A live plugin instance. Owned by a single thread (the audio worker).
pub struct PluginInstance {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    process: TypedFunc<(i32, i32, i32, i32, f64), i32>,
    set_param: Option<TypedFunc<(i32, f32), i32>>,
    in_ptr: u32,
    out_ptr: u32,
    in_bytes: Vec<u8>,
    frames_capacity: usize,
    failed: Option<String>,
}

impl PluginInstance {
    fn allocate_buffers(&mut self, frames: usize) -> Result<(), PluginError> {
        let Some(bytes) = frames.checked_mul(2).and_then(|value| value.checked_mul(4)) else {
            return Err(PluginError("버퍼 크기 계산 오류".to_string()));
        };
        if self.in_ptr != 0 && self.frames_capacity >= frames {
            return Ok(());
        }
        let in_ptr = self
            .alloc
            .call(&mut self.store, bytes as i32)
            .map_err(|error| PluginError(format!("alloc 실패: {error}")))?;
        let out_ptr = self
            .alloc
            .call(&mut self.store, bytes as i32)
            .map_err(|error| PluginError(format!("alloc 실패: {error}")))?;
        if in_ptr <= 0 || out_ptr <= 0 {
            return Err(PluginError(
                "플러그인 alloc이 버퍼를 할당하지 못했습니다".to_string(),
            ));
        }
        let memory_size = self.memory.data_size(&self.store);
        let in_end = (in_ptr as usize).saturating_add(bytes);
        let out_end = (out_ptr as usize).saturating_add(bytes);
        if in_end > memory_size || out_end > memory_size {
            return Err(PluginError(
                "플러그인이 할당한 버퍼가 메모리 범위를 벗어났습니다".to_string(),
            ));
        }
        self.in_ptr = in_ptr as u32;
        self.out_ptr = out_ptr as u32;
        self.frames_capacity = frames;
        self.in_bytes = vec![0u8; bytes];
        Ok(())
    }

    /// Processes interleaved f32 samples in place. If the plugin traps, returns
    /// non-zero, or misbehaves, it is marked failed and this and all later
    /// calls return an error immediately (the audio engine bypasses it).
    pub fn process(
        &mut self,
        samples: &mut [f32],
        channels: u16,
        sample_rate: u32,
    ) -> Result<(), PluginError> {
        if let Some(reason) = &self.failed {
            return Err(PluginError(reason.clone()));
        }
        let channels = channels.max(1) as usize;
        let total_frames = samples.len() / channels;
        let mut frame_offset = 0usize;

        while frame_offset < total_frames {
            let frames = (total_frames - frame_offset)
                .min(self.frames_capacity.max(1))
                .min(MAX_CHUNK_FRAMES);
            let sample_count = frames * channels;
            let byte_len = sample_count * 4;
            if self.in_bytes.len() < byte_len {
                return self.fail("처리할 샘플 수가 할당된 버퍼보다 큽니다");
            }

            let sample_start = frame_offset * channels;
            for (index, sample) in samples[sample_start..sample_start + sample_count]
                .iter()
                .enumerate()
            {
                self.in_bytes[index * 4..index * 4 + 4].copy_from_slice(&sample.to_le_bytes());
            }

            let in_start = self.in_ptr as usize;
            let Some(in_end) = in_start.checked_add(byte_len) else {
                return self.fail("입력 버퍼 주소 오버플로");
            };
            if in_end > self.memory.data_size(&self.store) {
                return self.fail("입력 버퍼가 게스트 메모리 범위를 벗어났습니다");
            }
            {
                let memory = self.memory.data_mut(&mut self.store);
                memory[in_start..in_end].copy_from_slice(&self.in_bytes[..byte_len]);
            }

            if let Err(error) = set_fuel(&mut self.store, FUEL_PER_BLOCK) {
                return self.fail(&error.0);
            }
            let code = match self.process.call(
                &mut self.store,
                (
                    self.in_ptr as i32,
                    self.out_ptr as i32,
                    frames as i32,
                    channels as i32,
                    sample_rate as f64,
                ),
            ) {
                Ok(code) => code,
                Err(error) => {
                    let message = format!("플러그인 실행 오류: {error}");
                    return self.fail(&message);
                }
            };
            if code != 0 {
                return self.fail(&format!("플러그인이 오류 코드 {code}를 반환했습니다"));
            }

            let out_start = self.out_ptr as usize;
            let Some(out_end) = out_start.checked_add(byte_len) else {
                return self.fail("출력 버퍼 주소 오버플로");
            };
            if out_end > self.memory.data_size(&self.store) {
                return self.fail("출력 버퍼가 게스트 메모리 범위를 벗어났습니다");
            }
            {
                let memory = self.memory.data(&self.store);
                for (index, sample) in samples[sample_start..sample_start + sample_count]
                    .iter_mut()
                    .enumerate()
                {
                    let base = out_start + index * 4;
                    let value = f32::from_le_bytes([
                        memory[base],
                        memory[base + 1],
                        memory[base + 2],
                        memory[base + 3],
                    ]);
                    // Never let a plugin inject NaN/Infinity or absurd levels downstream.
                    *sample = if value.is_finite() {
                        value.clamp(-4.0, 4.0)
                    } else {
                        0.0
                    };
                }
            }

            frame_offset += frames;
        }
        Ok(())
    }

    /// Pushes one parameter value to the guest (`set_param`). The host layer
    /// clamps values to the manifest range before calling this.
    pub fn set_param(&mut self, index: usize, value: f32) -> Result<(), PluginError> {
        if let Some(reason) = &self.failed {
            return Err(PluginError(reason.clone()));
        }
        let Some(func) = self.set_param.clone() else {
            return Err(PluginError(
                "플러그인에 set_param export가 없습니다 (params를 쓰려면 필요)".to_string(),
            ));
        };
        set_fuel(&mut self.store, FUEL_PER_BLOCK)?;
        let code = func
            .call(&mut self.store, (index as i32, value))
            .map_err(|error| PluginError(format!("set_param 실행 오류: {error}")))?;
        if code != 0 {
            return Err(PluginError(format!(
                "set_param이 오류 코드 {code}를 반환했습니다 (index {index})"
            )));
        }
        Ok(())
    }

    /// Applies parameter values by manifest order.
    pub fn apply_params(&mut self, values: &[f32]) -> Result<(), PluginError> {
        for (index, value) in values.iter().enumerate() {
            self.set_param(index, *value)?;
        }
        Ok(())
    }

    fn fail<T>(&mut self, message: &str) -> Result<T, PluginError> {
        self.failed = Some(message.to_string());
        Err(PluginError(message.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_manifest_is_valid() {
        let manifest = PluginManifest::parse(BUILTIN_EXAMPLE_MANIFEST).expect("builtin manifest");
        assert_eq!(manifest.id, "example-warmth");
        assert_eq!(manifest.kind, "dsp");
        assert_eq!(manifest.abi_version, 1);
        assert_eq!(manifest.params.len(), 2);
        assert_eq!(manifest.params[0].id, "drive");
        assert_eq!(manifest.params[1].id, "mix");
        // A UTF-8 BOM (Notepad / PowerShell -Encoding UTF8) is tolerated.
        let with_bom = format!("\u{feff}{BUILTIN_EXAMPLE_MANIFEST}");
        let bom = PluginManifest::parse(&with_bom).expect("BOM manifest");
        assert_eq!(bom.id, "example-warmth");
        assert_eq!(bom.params.len(), 2);
    }

    #[test]
    fn theme_studio_manifest_is_valid() {
        let source = include_str!("../../../plugins/theme-studio/plugin.json");
        let manifest = PluginManifest::parse(source).expect("theme studio manifest");
        assert_eq!(manifest.id, "theme-studio");
        assert_eq!(manifest.kind, "tool");
        assert_eq!(manifest.places[0].id, "studio");
        assert_eq!(manifest.may.len(), 2);
    }

    #[test]
    fn params_drive_processing_and_missing_export_is_reported() {
        let host = PluginHost::new().expect("engine");
        let mut plugin = host
            .instantiate(BUILTIN_EXAMPLE_WASM)
            .expect("instantiate");
        let input: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.4).collect();

        // mix = 0 -> pure dry signal.
        plugin.set_param(1, 0.0).expect("mix=0");
        let mut out = input.clone();
        plugin.process(&mut out, 2, 48_000).expect("process dry");
        for (a, b) in out.iter().zip(input.iter()) {
            assert!((a - b).abs() < 1e-6, "dry passthrough mismatch: {a} vs {b}");
        }

        // Low drive vs high drive produce different saturation amounts.
        plugin.set_param(1, 1.0).expect("mix=1");
        plugin.set_param(0, 1.0).expect("drive=1");
        let mut low = input.clone();
        plugin.process(&mut low, 2, 48_000).expect("process low drive");
        plugin.set_param(0, 4.0).expect("drive=4");
        let mut high = input.clone();
        plugin.process(&mut high, 2, 48_000).expect("process high drive");
        assert!(low
            .iter()
            .zip(high.iter())
            .any(|(a, b)| (a - b).abs() > 1e-3));

        // Unknown parameter index is rejected.
        assert!(plugin.set_param(9, 1.0).is_err());

        // A module with the base ABI but no set_param export cannot take params.
        let no_params = r#"(module
            (memory (export "memory") 1)
            (func (export "plugin_abi_version") (result i32) i32.const 1)
            (func (export "alloc") (param i32) (result i32) i32.const 1024)
            (func (export "process") (param i32 i32 i32 i32 f64) (result i32) i32.const 0))"#;
        let mut bare = host
            .instantiate(no_params.as_bytes())
            .expect("instantiate bare");
        let error = bare.set_param(0, 0.5).unwrap_err();
        assert!(
            error.0.contains("set_param"),
            "unexpected error: {}",
            error.0
        );
    }

    #[test]
    fn manifest_validates_params_and_kinds() {
        let visualizer = r#"{
          "abiVersion": 1, "id": "viz-demo", "name": "Viz", "version": "1.0.0",
          "kind": "visualizer", "entry": "visualizer.js"
        }"#;
        let manifest = PluginManifest::parse(visualizer).expect("visualizer manifest");
        assert_eq!(manifest.kind, "visualizer");

        let unsafe_entry = visualizer.replace("visualizer.js", "../escape.js");
        assert!(PluginManifest::parse(&unsafe_entry).is_err());

        let viz_with_params = visualizer.replace(
            "\"entry\": \"visualizer.js\"",
            "\"entry\": \"visualizer.js\", \"params\": [{\"id\": \"gain\", \"name\": \"Gain\", \"min\": 0, \"max\": 1, \"default\": 0.5}]",
        );
        assert!(PluginManifest::parse(&viz_with_params).is_err());

        let bad_range = BUILTIN_EXAMPLE_MANIFEST.replace("\"min\": 0.25", "\"min\": 9.0");
        assert!(PluginManifest::parse(&bad_range).is_err());

        let unknown_kind = visualizer.replace("\"visualizer\"", "\"decoder\"");
        assert!(PluginManifest::parse(&unknown_kind).is_err());

        let action = r#"{
          "abiVersion": 1, "id": "cover-finder-demo", "name": "Cover Finder", "version": "1.0.0",
          "kind": "action", "action": "cover-finder", "menuLabel": "커버 찾기"
        }"#;
        let manifest = PluginManifest::parse(action).expect("action manifest");
        assert_eq!(manifest.kind, "action");
        assert_eq!(manifest.action.as_deref(), Some("cover-finder"));
        assert_eq!(manifest.menu_label.as_deref(), Some("커버 찾기"));
        assert!(manifest.params.is_empty());
        assert!(PluginManifest::parse(&action.replace("\"action\": \"cover-finder\", ", "")).is_err());
        assert!(PluginManifest::parse(&action.replace("cover-finder", "../bad")).is_err());
        assert!(PluginManifest::parse(&action.replace("커버 찾기", " ")).is_err());
        let action_with_params = action.replace(
            "\"menuLabel\": \"커버 찾기\"",
            "\"menuLabel\": \"커버 찾기\", \"params\": [{\"id\": \"size\", \"name\": \"Size\", \"min\": 1, \"max\": 2, \"default\": 1}]",
        );
        assert!(PluginManifest::parse(&action_with_params).is_err());

        // tool plugins: pages (`places`) + capabilities (`may`).
        let tool = r#"{
          "abiVersion": 1, "id": "theme-studio-demo", "name": "Theme Studio", "version": "1.0.0",
          "kind": "tool", "entry": "main.js",
          "places": [{ "id": "studio", "label": "Theme Studio", "icon": "palette" }],
          "may": [{ "capability": "looks", "why": "테마 미리보기와 저장" }]
        }"#;
        let manifest = PluginManifest::parse(tool).expect("tool manifest");
        assert_eq!(manifest.kind, "tool");
        assert_eq!(manifest.places[0].id, "studio");
        assert_eq!(manifest.may[0].capability, "looks");
        // tool requires places, safe entry and no parameters.
        assert!(PluginManifest::parse(&tool.replace(
            "\"places\": [{ \"id\": \"studio\", \"label\": \"Theme Studio\", \"icon\": \"palette\" }],",
            ""
        ))
        .is_err());
        assert!(PluginManifest::parse(&tool.replace("main.js", "../main.js")).is_err());
        assert!(PluginManifest::parse(&tool.replace(
            "\"may\": [{ \"capability\": \"looks\", \"why\": \"테마 미리보기와 저장\" }]",
            "\"may\": [], \"params\": [{\"id\": \"gain\", \"name\": \"Gain\", \"min\": 0, \"max\": 1, \"default\": 0.5}]"
        ))
        .is_err());
        // places ids/labels/icons and may capabilities are validated.
        assert!(PluginManifest::parse(&tool.replace("\"studio\"", "\"Bad Place\"")).is_err());
        assert!(PluginManifest::parse(&tool.replace("Theme Studio\", \"icon", "   \", \"icon")).is_err());
        assert!(PluginManifest::parse(&tool.replace("\"palette\"", "\"Bad Icon\"")).is_err());
        assert!(PluginManifest::parse(&tool.replace("\"looks\"", "\"filesystem\"")).is_err());
        assert!(PluginManifest::parse(&tool.replace("\"테마 미리보기와 저장\"", "\"  \"")).is_err());
        let dup_place = r#"{
          "abiVersion": 1, "id": "theme-studio-demo", "name": "Theme Studio", "version": "1.0.1",
          "kind": "tool", "entry": "main.js",
          "places": [
            { "id": "studio", "label": "A" },
            { "id": "studio", "label": "B" }
          ]
        }"#;
        assert!(PluginManifest::parse(dup_place).is_err());
        // Other kinds cannot declare places/may.
        let action_with_may = action.replace(
            "\"menuLabel\": \"커버 찾기\"",
            "\"menuLabel\": \"커버 찾기\", \"may\": [{ \"capability\": \"looks\", \"why\": \"x\" }]",
        );
        assert!(PluginManifest::parse(&action_with_may).is_err());
        // `storage` is the second supported capability; duplicates still fail.
        let tool_storage = r#"{
          "abiVersion": 1, "id": "studio-store", "name": "Studio", "version": "1.0.0",
          "kind": "tool", "entry": "main.js",
          "places": [{ "id": "studio", "label": "Studio" }],
          "may": [
            { "capability": "looks", "why": "테마 미리보기와 저장" },
            { "capability": "storage", "why": "설정을 기억" }
          ]
        }"#;
        let manifest = PluginManifest::parse(tool_storage).expect("tool with storage");
        assert_eq!(manifest.may.len(), 2);
        assert_eq!(manifest.may[1].capability, "storage");
        let duplicate = tool_storage.replace(
            "{ \"capability\": \"storage\", \"why\": \"설정을 기억\" }",
            "{ \"capability\": \"looks\", \"why\": \"again\" }",
        );
        assert!(PluginManifest::parse(&duplicate).is_err());
    }

    #[test]
    fn builtin_plugin_processes_audio_in_chunks() {
        let host = PluginHost::new().expect("engine");
        let mut plugin = host
            .instantiate(BUILTIN_EXAMPLE_WASM)
            .expect("instantiate builtin plugin");

        let mut samples: Vec<f32> = (0..6000)
            .map(|index| (index as f32 * 0.03).sin() * 0.5)
            .collect();
        let input = samples.clone();
        for chunk in samples.chunks_mut(1000) {
            plugin.process(chunk, 2, 48_000).expect("process chunk");
        }
        assert!(samples
            .iter()
            .zip(input.iter())
            .any(|(out, inp)| (out - inp).abs() > 1e-4));
        assert!(samples.iter().all(|value| value.is_finite()));
        // Processing again must keep working (buffers and fuel are reused).
        let mut again = vec![0.25f32; 256];
        plugin.process(&mut again, 2, 44_100).expect("second run");
        assert!(again.iter().any(|value| (*value - 0.25).abs() > 1e-4));
    }

    #[test]
    fn rejects_garbage_and_bad_abi_modules() {
        let host = PluginHost::new().expect("engine");
        assert!(host.compile(b"not wasm at all").is_err());

        let wrong_abi = r#"(module
            (memory (export "memory") 1)
            (func (export "plugin_abi_version") (result i32) i32.const 99))"#;
        let error = host.compile(wrong_abi.as_bytes()).unwrap_err();
        assert!(
            error.0.contains("99") || error.0.contains("abi") || error.0.contains("ABI"),
            "unexpected error: {}",
            error.0
        );

        let missing_process = r#"(module
            (memory (export "memory") 1)
            (func (export "plugin_abi_version") (result i32) i32.const 1)
            (func (export "alloc") (param i32) (result i32) i32.const 1024))"#;
        let error = host.compile(missing_process.as_bytes()).unwrap_err();
        assert!(error.0.contains("process"), "unexpected error: {}", error.0);
    }

    #[test]
    fn infinite_loop_is_stopped_by_fuel_and_marks_instance_failed() {
        let host = PluginHost::new().expect("engine");
        let looping = r#"(module
            (memory (export "memory") 1)
            (func (export "plugin_abi_version") (result i32) i32.const 1)
            (func (export "alloc") (param i32) (result i32) i32.const 1024)
            (func (export "process") (param i32 i32 i32 i32 f64) (result i32)
                (loop $spin br $spin)
                i32.const 0))"#;
        let mut plugin = host.instantiate(looping.as_bytes()).expect("instantiate");
        let start = std::time::Instant::now();
        let mut samples = vec![0.1f32; 64];
        let first = plugin.process(&mut samples, 2, 48_000);
        assert!(first.is_err(), "infinite loop must trap via fuel");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(3),
            "fuel trap took too long: {:?}",
            start.elapsed()
        );
        // Failed instances short-circuit on later calls.
        let second = plugin.process(&mut samples, 2, 48_000);
        assert!(second.is_err());
    }
}
