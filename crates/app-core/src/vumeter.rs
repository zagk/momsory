//! AIMP analog VU meter skin loader for the built-in `vumeter` plugin.
//!
//! AIMP analog skins are ZIP archives (or folders) containing `skin.ini` and
//! PNG layers (`BG.png`, `L_0/L_1/L_2.png`, `R_0/R_1/R_2.png`, or single-panel
//! `0/1/2.png`). ZIP archives are parsed fully in memory with the `zip` crate —
//! no extraction and no modification of the archive are performed.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;
use zip::ZipArchive;

const MAX_ENTRY_BYTES: u64 = 20 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 80 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;

pub const BUILTIN_VUMETER_ZIPS: &[(&str, &[u8])] = &[
    ("meter1", include_bytes!("../../../plugins/vumeter/meter1.zip")),
    ("meter2", include_bytes!("../../../plugins/vumeter/meter2.zip")),
];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VuMeterSkinInfo {
    pub id: String,
    pub name: String,
    pub built_in: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VuPanelConfig {
    pub min_angle: f32,
    pub min_level: f32,
    pub zero_angle: f32,
    pub zero_level: f32,
    pub max_angle: f32,
    pub max_level: f32,
    pub pivot_point_x: f32,
    pub pivot_point_y: f32,
    pub mobility_negative: f32,
    pub mobility_positive: f32,
}

impl Default for VuPanelConfig {
    fn default() -> Self {
        Self {
            min_angle: 0.0,
            min_level: 0.0,
            zero_angle: 0.0,
            zero_level: 0.0,
            max_angle: 0.0,
            max_level: 0.0,
            pivot_point_x: 0.0,
            pivot_point_y: 0.0,
            mobility_negative: 0.0,
            mobility_positive: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VuPanelBundle {
    pub face: String,
    pub needle: String,
    pub glass: Option<String>,
    pub width: u32,
    pub height: u32,
    pub config: VuPanelConfig,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VuMeterSkinBundle {
    pub id: String,
    pub name: String,
    pub background: Option<String>,
    pub left: VuPanelBundle,
    pub right: Option<VuPanelBundle>,
    /// True for AIMP single-panel skins (0.png/1.png/2.png, `[VU]` section).
    pub single: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VuMeterSkinsResponse {
    pub skins: Vec<VuMeterSkinInfo>,
    pub active_skin: String,
    pub bundle: VuMeterSkinBundle,
}

enum SkinSource {
    Builtin(&'static [u8]),
    ZipFile(PathBuf),
    Folder(PathBuf),
}

struct SkinDescriptor {
    info: VuMeterSkinInfo,
    source: SkinSource,
}

fn compare_skin_ids(id: &str, name: &str) -> (String, String) {
    (id.to_ascii_lowercase(), name.to_string())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn push_dir_unique(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if dir.is_dir() && !dirs.iter().any(|existing| same_dir(existing, &dir)) {
        dirs.push(dir);
    }
}

/// Folders scanned for user AIMP VU skins (each contains `*.zip` or skin folders):
/// 1. `<data dir>/plugins/vumeter` (AppData plugins)
/// 2. `<exe dir>/plugins/vumeter` (portable / next to the executable)
/// 3. `<working dir>/plugins/vumeter`
/// 4. repository `plugins/vumeter` (dev builds; built-in sources live there)
fn runtime_skin_dirs(plugins_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(plugins_dir) = plugins_dir {
        push_dir_unique(&mut dirs, plugins_dir.join("vumeter"));
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        push_dir_unique(&mut dirs, exe_dir.join("plugins").join("vumeter"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_dir_unique(&mut dirs, cwd.join("plugins").join("vumeter"));
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo_root) = manifest_dir.parent().and_then(Path::parent) {
        push_dir_unique(&mut dirs, repo_root.join("plugins").join("vumeter"));
    }
    dirs
}

fn is_readable_zip(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if metadata.len() == 0 {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    ZipArchive::new(file).is_ok_and(|archive| archive.len() > 0)
}

fn collect_descriptors(plugins_dir: Option<&Path>) -> Vec<SkinDescriptor> {
    let mut entries: BTreeMap<String, SkinDescriptor> = BTreeMap::new();
    // Built-ins always win their ids (`meter1`, `meter2`); repo copies of those
    // zips are ignored instead of being listed twice as user skins.
    for &(id, bytes) in BUILTIN_VUMETER_ZIPS {
        entries.insert(
            id.to_string(),
            SkinDescriptor {
                info: VuMeterSkinInfo {
                    id: id.to_string(),
                    name: id.to_string(),
                    built_in: true,
                },
                source: SkinSource::Builtin(bytes),
            },
        );
    }
    for skin_dir in runtime_skin_dirs(plugins_dir) {
        let Ok(read_dir) = fs::read_dir(&skin_dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = read_dir.filter_map(Result::ok).map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let Some(raw_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if path.is_file() {
                let is_zip = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
                if !is_zip || !is_readable_zip(&path) {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(raw_name);
                let (id, name) = compare_skin_ids(stem, stem);
                if id.is_empty() || entries.contains_key(&id) {
                    continue;
                }
                entries.insert(
                    id.clone(),
                    SkinDescriptor {
                        info: VuMeterSkinInfo {
                            id,
                            name,
                            built_in: false,
                        },
                        source: SkinSource::ZipFile(path),
                    },
                );
            } else if path.is_dir() && has_skin_ini(&path) {
                let (id, name) = compare_skin_ids(raw_name, raw_name);
                if id.is_empty() || entries.contains_key(&id) {
                    continue;
                }
                entries.insert(
                    id.clone(),
                    SkinDescriptor {
                        info: VuMeterSkinInfo {
                            id,
                            name,
                            built_in: false,
                        },
                        source: SkinSource::Folder(path),
                    },
                );
            }
        }
    }
    entries.into_values().collect()
}

fn has_skin_ini(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.eq_ignore_ascii_case("skin.ini") && entry.path().is_file()
            })
        })
    })
}

/// Lists available AIMP analog VU skins: built-in `meter1`/`meter2` plus any
/// `.zip` files or folders placed in `<plugins dir>/vumeter/`.
pub fn list_skins(plugins_dir: Option<&Path>) -> Vec<VuMeterSkinInfo> {
    collect_descriptors(plugins_dir)
        .into_iter()
        .map(|descriptor| descriptor.info)
        .collect()
}

/// Loads one skin by id. ZIP archives are decoded in memory (never extracted).
pub fn load_skin(plugins_dir: Option<&Path>, skin_id: &str) -> Result<VuMeterSkinBundle, String> {
    let descriptors = collect_descriptors(plugins_dir);
    let wanted = skin_id.to_ascii_lowercase();
    let descriptor = descriptors
        .into_iter()
        .find(|descriptor| descriptor.info.id == wanted)
        .ok_or_else(|| format!("VU 미터 스킨을 찾을 수 없습니다: {skin_id}"))?;
    let id = descriptor.info.id.clone();
    let name = descriptor.info.name.clone();
    let files = match descriptor.source {
        SkinSource::Builtin(bytes) => files_from_zip(bytes)
            .map_err(|error| format!("내장 VU 스킨 '{id}' ZIP을 읽지 못했습니다: {error}"))?,
        SkinSource::ZipFile(path) => {
            let bytes = fs::read(&path)
                .map_err(|error| format!("VU 스킨 ZIP을 읽지 못했습니다 ({}): {error}", path.display()))?;
            files_from_zip(&bytes)
                .map_err(|error| format!("VU 스킨 '{id}' ZIP을 읽지 못했습니다: {error}"))?
        }
        SkinSource::Folder(path) => files_from_folder(&path)
            .map_err(|error| format!("VU 스킨 폴더 '{id}'를 읽지 못했습니다: {error}"))?,
    };
    build_bundle(id, name, &files)
}

fn files_from_zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|error| format!("ZIP 형식 오류: {error}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!(
            "ZIP 항목이 너무 많습니다 ({} > {MAX_ENTRIES})",
            archive.len()
        ));
    }
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("ZIP 항목 읽기 실패: {error}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|error| format!("ZIP 항목 이름 읽기 실패: {error}"))?
            .replace('\\', "/");
        let basename = name.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        if basename.is_empty() || (!basename.ends_with(".png") && basename != "skin.ini") {
            continue;
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(format!("ZIP 항목 '{basename}'이 너무 큽니다"));
        }
        let mut data = Vec::with_capacity(entry.size().min(MAX_TOTAL_BYTES as u64) as usize);
        entry
            .read_to_end(&mut data)
            .map_err(|error| format!("ZIP 항목 '{basename}' 압축 해제 실패: {error}"))?;
        total = total.saturating_add(data.len());
        if data.len() as u64 > MAX_ENTRY_BYTES || total > MAX_TOTAL_BYTES {
            return Err("VU 스킨 이미지 용량 제한을 초과했습니다".to_string());
        }
        files.insert(basename, data);
    }
    if files.is_empty() {
        return Err("ZIP에 skin.ini/PNG 파일이 없습니다".to_string());
    }
    Ok(files)
}

fn files_from_folder(folder: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    let entries = fs::read_dir(folder).map_err(|error| error.to_string())?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".png") && lower != "skin.ini" {
            continue;
        }
        let bytes = fs::read(&path).map_err(|error| format!("{name}: {error}"))?;
        total = total.saturating_add(bytes.len());
        if bytes.len() as u64 > MAX_ENTRY_BYTES || total > MAX_TOTAL_BYTES {
            return Err("VU 스킨 이미지 용량 제한을 초과했습니다".to_string());
        }
        files.insert(lower, bytes);
    }
    if files.is_empty() {
        return Err("폴더에 skin.ini/PNG 파일이 없습니다".to_string());
    }
    Ok(files)
}

fn parse_ini(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current = String::new();
    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current = section.trim().to_ascii_lowercase();
            sections.entry(current.clone()).or_default();
        } else if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(current.clone())
                .or_default()
                .insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    sections
}

fn parse_f32(map: &BTreeMap<String, String>, key: &str) -> f32 {
    map.get(key)
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn panel_config(section: Option<&BTreeMap<String, String>>) -> VuPanelConfig {
    let Some(map) = section else {
        return VuPanelConfig::default();
    };
    VuPanelConfig {
        min_angle: parse_f32(map, "minangle"),
        min_level: parse_f32(map, "minlevel"),
        zero_angle: parse_f32(map, "zeroangle"),
        zero_level: parse_f32(map, "zerolevel"),
        max_angle: parse_f32(map, "maxangle"),
        max_level: parse_f32(map, "maxlevel"),
        pivot_point_x: parse_f32(map, "pivotpointx"),
        pivot_point_y: parse_f32(map, "pivotpointy"),
        mobility_negative: parse_f32(map, "mobilitynegative"),
        mobility_positive: parse_f32(map, "mobilitypositive"),
    }
}

fn png_data_url(bytes: &[u8]) -> String {
    skin_core::data_url("vu.png", bytes)
}

/// Width/height from a PNG IHDR chunk (fallback 900x570 when malformed).
fn png_size(bytes: &[u8]) -> (u32, u32) {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if width > 0 && height > 0 {
            return (width, height);
        }
    }
    (900, 570)
}

fn build_panel(
    files: &BTreeMap<String, Vec<u8>>,
    prefix: &str,
    config: VuPanelConfig,
) -> Result<VuPanelBundle, String> {
    let (face_key, needle_key, glass_key) = if prefix.is_empty() {
        ("0.png".to_string(), "1.png".to_string(), "2.png".to_string())
    } else {
        (
            format!("{prefix}_0.png"),
            format!("{prefix}_1.png"),
            format!("{prefix}_2.png"),
        )
    };
    let face = files
        .get(&face_key)
        .ok_or_else(|| format!("VU 스킨에 {face_key} 파일이 없습니다"))?;
    let needle = files
        .get(&needle_key)
        .ok_or_else(|| format!("VU 스킨에 {needle_key} 파일이 없습니다"))?;
    let (width, height) = png_size(face);
    Ok(VuPanelBundle {
        face: png_data_url(face),
        needle: png_data_url(needle),
        glass: files.get(&glass_key).map(|bytes| png_data_url(bytes)),
        width,
        height,
        config,
    })
}

fn build_bundle(
    id: String,
    name: String,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<VuMeterSkinBundle, String> {
    let ini_bytes = files
        .get("skin.ini")
        .ok_or_else(|| "VU 스킨에 skin.ini 파일이 없습니다".to_string())?;
    let ini = String::from_utf8_lossy(ini_bytes);
    let sections = parse_ini(&ini);
    let background = files.get("bg.png").map(|bytes| png_data_url(bytes));

    let has_dual = files.contains_key("l_0.png")
        && files.contains_key("l_1.png")
        && files.contains_key("r_0.png")
        && files.contains_key("r_1.png");
    if has_dual {
        let left = build_panel(
            files,
            "l",
            panel_config(sections.get("vu_l")),
        )?;
        let right = build_panel(
            files,
            "r",
            panel_config(sections.get("vu_r")),
        )?;
        Ok(VuMeterSkinBundle {
            id,
            name,
            background,
            left,
            right: Some(right),
            single: false,
        })
    } else if files.contains_key("0.png") && files.contains_key("1.png") {
        let left = build_panel(files, "", panel_config(sections.get("vu")))?;
        Ok(VuMeterSkinBundle {
            id,
            name,
            background,
            left,
            right: None,
            single: true,
        })
    } else {
        Err("AIMP VU 스킨 이미지 구성을 찾지 못했습니다 (L_0/R_0 또는 0.png 필요)".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "momsory-vumeter-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn builtin_zip_skins_are_read_without_extraction() {
        let skins = list_skins(None);
        assert!(skins.iter().any(|skin| skin.id == "meter1" && skin.built_in));
        assert!(skins.iter().any(|skin| skin.id == "meter2" && skin.built_in));

        let bundle = load_skin(None, "meter1").expect("load meter1 builtin zip");
        assert_eq!(bundle.id, "meter1");
        assert!(!bundle.single);
        assert!(bundle.background.as_deref().is_some_and(|url| url.starts_with("data:image/png;base64,")));
        assert_eq!(bundle.left.config.pivot_point_x, 467.0);
        assert_eq!(bundle.left.config.pivot_point_y, 550.0);
        assert_eq!(bundle.left.config.min_angle, -45.0);
        assert_eq!(bundle.left.config.zero_angle, 25.0);
        assert_eq!(bundle.left.config.max_level, 3.0);
        let right = bundle.right.expect("dual panel");
        assert_eq!(right.config.pivot_point_x, 407.0);
        assert!(bundle.left.glass.is_some());
        assert!(right.needle.starts_with("data:image/png;base64,"));

        let second = load_skin(None, "meter2").expect("load meter2 builtin zip");
        assert!(second.right.is_some());
        assert_ne!(second.left.face, bundle.left.face);
    }

    #[test]
    fn external_zip_and_folder_skins_are_listed_and_loaded() {
        let root = temp_dir("ext");
        let plugins_dir = root.join("plugins");
        let skin_dir = plugins_dir.join("vumeter");
        fs::create_dir_all(&skin_dir).expect("create vumeter dir");
        // Reuse the unchanged AIMP zip bytes as an external skin archive.
        fs::write(skin_dir.join("custom.zip"), BUILTIN_VUMETER_ZIPS[0].1)
            .expect("write external zip");
        // Broken/empty archives are ignored, and external copies of built-in ids
        // do not shadow the embedded skins.
        fs::write(skin_dir.join("broken.zip"), b"").expect("write empty zip");
        fs::write(skin_dir.join("meter1.zip"), BUILTIN_VUMETER_ZIPS[0].1)
            .expect("write builtin-named external zip");

        // Folder skin (single-panel AIMP layout: 0/1/2.png + [VU]).
        let folder = skin_dir.join("mini");
        fs::create_dir_all(&folder).expect("create folder skin");
        let png_stub = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        fs::write(folder.join("0.png"), png_stub).expect("write 0.png");
        fs::write(folder.join("1.png"), png_stub).expect("write 1.png");
        fs::write(
            folder.join("skin.ini"),
            "[VU]\nMinAngle=-40\nMinLevel=-20\nZeroAngle=0\nZeroLevel=0\nMaxAngle=40\nMaxLevel=3\nPivotPointX=100\nPivotPointY=200\nMobilityNegative=0.03\nMobilityPositive=0.08\n",
        )
        .expect("write skin.ini");

        let skins = list_skins(Some(&plugins_dir));
        let ids: Vec<&str> = skins.iter().map(|skin| skin.id.as_str()).collect();
        assert!(ids.contains(&"custom"));
        assert!(ids.contains(&"mini"));
        assert!(!ids.contains(&"broken"));
        assert_eq!(ids.iter().filter(|id| **id == "meter1").count(), 1);
        assert!(skins.iter().find(|skin| skin.id == "meter1").is_some_and(|skin| skin.built_in));
        assert!(skins.iter().find(|skin| skin.id == "custom").is_some_and(|skin| !skin.built_in));

        let custom = load_skin(Some(&plugins_dir), "custom").expect("load external zip");
        assert_eq!(custom.left.config.pivot_point_x, 467.0);
        let mini = load_skin(Some(&plugins_dir), "mini").expect("load folder skin");
        assert!(mini.single);
        assert!(mini.right.is_none());
        assert_eq!(mini.left.config.pivot_point_x, 100.0);
        assert_eq!(mini.left.config.min_angle, -40.0);
        assert!(load_skin(Some(&plugins_dir), "missing").is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
