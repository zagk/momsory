//! Skin discovery and loading for the player.
//!
//! Built-in skins are embedded via `skin-core`; user skins live in
//! `<app config>/skins/<id>/skin.json` with assets resolved inside that folder.
//! Resource files are handed to the WebView as `data:` URLs so the frontend
//! never needs filesystem access.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;
use skin_core::{builtin, data_url, validate_skin, Diagnostic, Skin};

pub const DEFAULT_SKIN_ID: &str = "default";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinInfo {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub built_in: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinBundle {
    pub id: String,
    pub skin: Skin,
    /// resource src path (as written in skin.json) -> data URL
    pub assets: BTreeMap<String, String>,
}

pub fn format_diagnostics(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(|item| format!("{} ({}) {}", item.code, item.path, item.message))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn load_dir_skin(dir: &Path) -> Result<Skin, String> {
    let json_path = dir.join("skin.json");
    let source = fs::read_to_string(&json_path)
        .map_err(|error| format!("skin.json 읽기 실패 ({}): {error}", json_path.display()))?;
    validate_skin(&source, Some(dir)).map_err(|diagnostics| format_diagnostics(&diagnostics))
}

/// Lists the built-in "Modern" UI, embedded skins, and valid user skins in the
/// app config `skins/` folder. Invalid user skins are skipped (use the `skin`
/// CLI to diagnose them).
pub fn list_skins(skins_dir: Option<&Path>) -> Vec<SkinInfo> {
    let mut skins = vec![SkinInfo {
        id: DEFAULT_SKIN_ID.to_string(),
        name: "Modern (기본)".to_string(),
        author: Some("momsory".to_string()),
        description: Some("momsory 기본 플레이어 UI".to_string()),
        built_in: true,
    }];

    for (_, source) in builtin::builtin_skins() {
        if let Ok(skin) = validate_skin(source, None) {
            skins.push(SkinInfo {
                id: skin.id,
                name: skin.name,
                author: skin.author,
                description: skin.description,
                built_in: true,
            });
        }
    }

    if let Some(dir) = skins_dir {
        if let Ok(entries) = fs::read_dir(dir) {
            let mut user_skins = Vec::new();
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(folder_name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if folder_name == DEFAULT_SKIN_ID
                    || folder_name == builtin::MODERN_TEMPLATE_ID
                    || skins.iter().any(|item| item.id == folder_name)
                {
                    continue;
                }
                let Ok(skin) = load_dir_skin(&path) else {
                    continue;
                };
                if skin.id != folder_name {
                    continue;
                }
                user_skins.push(SkinInfo {
                    id: skin.id,
                    name: skin.name,
                    author: skin.author,
                    description: skin.description,
                    built_in: false,
                });
            }
            user_skins.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
            skins.extend(user_skins);
        }
    }

    skins
}

/// Loads a skin bundle. `Ok(None)` means the built-in Modern UI (`default`).
pub fn load_bundle(skins_dir: Option<&Path>, id: &str) -> Result<Option<SkinBundle>, String> {
    if id == DEFAULT_SKIN_ID {
        return Ok(None);
    }

    for (builtin_id, source) in builtin::all_builtins() {
        if builtin_id == id {
            let skin =
                validate_skin(source, None).map_err(|diagnostics| format_diagnostics(&diagnostics))?;
            let mut assets = BTreeMap::new();
            for (src, content) in builtin::builtin_assets(builtin_id) {
                assets.insert(src.to_string(), data_url(src, content.as_bytes()));
            }
            return Ok(Some(SkinBundle {
                id: skin.id.clone(),
                skin,
                assets,
            }));
        }
    }

    let Some(dir) = skins_dir else {
        return Err("사용자 스킨 폴더를 찾을 수 없습니다".to_string());
    };
    let skin_dir = dir.join(id);
    if !skin_dir.is_dir() {
        return Err(format!("스킨을 찾을 수 없습니다: {id}"));
    }
    let skin = load_dir_skin(&skin_dir)?;
    if skin.id != id {
        return Err(format!(
            "스킨 폴더 이름과 skin.json의 id가 다릅니다 ('{id}' != '{}')",
            skin.id
        ));
    }

    let mut assets = BTreeMap::new();
    for resource in skin.resources.values() {
        let asset_path = skin_dir.join(&resource.src);
        let bytes = fs::read(&asset_path)
            .map_err(|error| format!("스킨 에셋을 읽을 수 없습니다 ({}): {error}", resource.src))?;
        assets.insert(resource.src.clone(), data_url(&resource.src, &bytes));
    }

    Ok(Some(SkinBundle {
        id: skin.id.clone(),
        skin,
        assets,
    }))
}
