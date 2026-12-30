//! Remote plugin market prototype.
//!
//! Mirrors the remote theme gallery (`remote_themes.rs`) for plugins:
//!
//! * Index URL: `MOMSORY_GPUI_PLUGIN_INDEX` (full URL of an `index.json`),
//!   falling back to [`DEFAULT_PLUGIN_INDEX_URL`] (the GitHub Pages host of
//!   the `momsory-plugins` repository).
//! * Index fetch: WinHTTP GET with the last good index cached at
//!   `<config>/plugin-gallery/index.json` keyed by URL (offline fallback).
//! * Package download: the entry's `file` (resolved relative to the index URL
//!   via the same rules as themes) is fetched with an 8 MiB cap, SHA-256 is
//!   verified when the index supplies `sha256`, and the ZIP is unpacked **in
//!   memory** with strict limits (≤ 64 entries, ≤ 8 MiB per file, ≤ 16 MiB
//!   total, safe relative paths only, no duplicates). Hidden metadata entries
//!   (`__MACOSX/…`, `.DS_Store`, …) are skipped; traversal/absolute paths and
//!   backslashes reject the whole package.
//! * Signatures: an entry may carry `signature` — a base64-wrapped minisign
//!   `.sig` over the raw ZIP bytes (same format as the updater manifest's
//!   `signature`). [`plugin_trust`] resolves the trusted keys from
//!   `MOMSORY_GPUI_PLUGIN_PUBKEY` (one base64 `.pub`, or several separated
//!   by commas/whitespace for key rotation; unset → the updater key) minus
//!   the key ids in `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` (16-hex ids or `.pub`
//!   values) and the index's own `revokedKeys` list. The signature's key id
//!   selects its key: revoked ids are rejected with
//!   `…서명 키 <ID>가 폐기되었습니다`, unknown ids with
//!   `…일치하는 신뢰 키가 없습니다`. Verification accepts legacy Ed25519
//!   signatures (`allow_legacy = true`); a `version:` field in the trusted
//!   comment must match the index `version` (leading `v` ignored). Unsigned
//!   entries stay installable unless
//!   `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE=1|true|yes|on`, and
//!   `MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNED_VERSION=1|true|yes|on` additionally
//!   requires the `version:` field. A declared signature that fails
//!   verification always rejects the package.
//! * Publisher delegation: the index may carry `delegations` — records
//!   `{ publisher, pubkey, signature }` where a root-trusted key signs
//!   `momsory-plugin-publisher-v1:<publisher>:<base64 .pub>`
//!   ([`delegation_message`]). Entries with a `publisher` accept packages
//!   signed by that publisher's delegated keys (and still by a root key);
//!   keys delegated to another publisher never verify them. Every delegation
//!   for the entry's publisher must verify against a root key (fail closed:
//!   revoked/unknown signer or a bad signature rejects the install), and
//!   `revokedKeys` / `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` apply to delegated keys
//!   as well. A `publisher` on an entry must be declared by at least one
//!   delegation.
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
//!   "revokedKeys": ["<optional 16-hex key id or base64 .pub>"],
//!   "revoked": ["<optional withdrawn plugin id>"],
//!   "delegations": [
//!     {
//!       "publisher": "acme",
//!       "pubkey": "<base64 of the publisher's minisign .pub text>",
//!       "signature": "<base64 .sig by a root key over delegation_message()>"
//!     }
//!   ],
//!   "plugins": [
//!     {
//!       "id": "pulse-lines",
//!       "name": "Pulse Lines",
//!       "version": "1.0.0",
//!       "author": "momsory",
//!       "publisher": "<optional publisher id declared in delegations>",
//!       "description": "…",
//!       "kind": "visualizer",
//!       "permissions": ["spectrum"],
//!       "file": "plugins/pulse-lines.zip",
//!       "sha256": "<optional 64-char hex>",
//!       "signature": "<optional base64 of the minisign .sig text>"
//!     }
//!   ]
//! }
//! ```
//!
//! `revoked` (optional, ≤ 256 kebab ids, deduplicated, no built-in ids)
//! lists plugin ids withdrawn by the index maintainer: the Plugin Market hides
//! their remote cards and active count and refuses to start a new install;
//! an installed local copy stays usable and is flagged `철회됨` (with a
//! warning banner) until the user removes it. Successful installs are
//! recorded in `<config>/plugin-gallery/installed.json` as
//! `{ "<id>": { "version", "sha256" } }` (the actual ZIP digest); a newer
//! index version **or** a changed ZIP hash at the same version marks the card
//! as `업데이트 가능` / `업데이트`, and removing the plugin forgets the record.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

use crate::remote_themes::{self, cache_dir as themes_cache_dir, sha256_hex};

/// Environment variable holding the full URL of the plugin index JSON.
pub const PLUGIN_INDEX_ENV: &str = "MOMSORY_GPUI_PLUGIN_INDEX";
/// Environment variable overriding the minisign public key(s) for plugin
/// packages: one base64 `.pub` value, or several separated by commas /
/// whitespace (key rotation). When unset the updater's configured key is used
/// (`MOMSORY_UPDATER_PUBKEY`, else the Tauri config pubkey).
pub const PUBKEY_ENV: &str = "MOMSORY_GPUI_PLUGIN_PUBKEY";
/// Environment variable revoking plugin signing keys: comma/whitespace
/// separated 16-hex key ids (e.g. `BB1B3CE9697AED5A`) or base64 `.pub` values.
/// Revoked keys are never trusted, even when still listed in
/// [`PUBKEY_ENV`] or the built-in default key.
pub const REVOKED_KEYS_ENV: &str = "MOMSORY_GPUI_PLUGIN_REVOKED_KEYS";
/// `1|true|yes|on` → every remote plugin package must carry a minisign
/// signature (`signature`) that verifies against [`configured_public_key`].
pub const REQUIRE_SIGNATURE_ENV: &str = "MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE";
/// `1|true|yes|on` → the signature's trusted comment must carry a `version:`
/// field matching the index `version`.
pub const REQUIRE_SIGNED_VERSION_ENV: &str = "MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNED_VERSION";
/// Default GitHub Pages index of the `momsory-plugins` repository.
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
pub const PLUGIN_KINDS: [&str; 5] = ["dsp", "visualizer", "action", "vumeter", "tool"];
/// Maximum number of `revokedKeys` entries accepted in one index.
pub const MAX_REVOKED_KEYS: usize = 64;
/// Maximum number of `delegations` records accepted in one index.
pub const MAX_DELEGATIONS: usize = 32;
/// Maximum number of `revoked` plugin ids accepted in one index.
pub const MAX_REVOKED_PLUGINS: usize = 256;

/// A remote plugin market index (`index.json`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginIndex {
    pub version: u32,
    pub name: String,
    pub updated: String,
    /// Key ids revoked by this index (normalized uppercase 16-hex ids). They
    /// are merged with `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS` during verification,
    /// so a maintainer can revoke a leaked signing key by publishing a new
    /// index without shipping an app update.
    pub revoked_keys: Vec<String>,
    /// Plugin ids withdrawn from the gallery by the index maintainer. Their
    /// remote cards are hidden and new installs are refused; installed local
    /// copies stay in place but are flagged and warned about.
    pub revoked: Vec<String>,
    /// Root-signed delegations binding a publisher id to its signing key(s).
    pub delegations: Vec<PublisherDelegation>,
    pub plugins: Vec<RemotePluginEntry>,
}

impl Default for PluginIndex {
    fn default() -> Self {
        Self {
            version: 1,
            name: String::new(),
            updated: String::new(),
            revoked_keys: Vec::new(),
            revoked: Vec::new(),
            delegations: Vec::new(),
            plugins: Vec::new(),
        }
    }
}

/// One root-signed publisher key delegation carried by the plugin index.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PublisherDelegation {
    /// Publisher id (same kebab rule as plugin ids).
    pub publisher: String,
    /// Canonical base64 of the delegated minisign `.pub` text.
    pub pubkey: String,
    /// Canonical base64 of the minisign `.sig` over
    /// [`delegation_message`] made by a root-trusted key.
    pub signature: String,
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
    /// Optional base64-wrapped minisign `.sig` over the raw ZIP bytes (same
    /// format as the updater manifest's `signature`).
    pub signature: String,
    /// Optional publisher id declared in the index `delegations`; packages
    /// signed by that publisher's delegated keys (or a root key) verify.
    pub publisher: String,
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
    let raw = crate::palette::strip_bom(raw);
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
    // Index-carried revocation list: 16-hex key ids or `.pub` values,
    // normalized to uppercase hex ids and deduplicated.
    if index.revoked_keys.len() > MAX_REVOKED_KEYS {
        return Err(format!(
            "원격 인덱스의 revokedKeys가 너무 많습니다 ({}개 > 최대 {MAX_REVOKED_KEYS}개)",
            index.revoked_keys.len()
        ));
    }
    let mut revoked: Vec<String> = Vec::new();
    for token in index.revoked_keys {
        let id = parse_revoked_key_token(&token)
            .map_err(|error| format!("원격 인덱스 revokedKeys: {error}"))?;
        let hex = format_key_id(&id);
        if !revoked.contains(&hex) {
            revoked.push(hex);
        }
    }
    index.revoked_keys = revoked;
    let builtin_ids = app_core::builtin_plugin_ids();
    // Withdrawn plugin ids: trimmed, lowercased kebab ids, deduplicated; the
    // built-in plugins cannot be revoked through the remote index.
    if index.revoked.len() > MAX_REVOKED_PLUGINS {
        return Err(format!(
            "원격 인덱스의 revoked가 너무 많습니다 ({}개 > 최대 {MAX_REVOKED_PLUGINS}개)",
            index.revoked.len()
        ));
    }
    let mut revoked_plugins = Vec::new();
    let mut revoked_seen = BTreeSet::new();
    for raw in std::mem::take(&mut index.revoked) {
        let id = raw.trim().to_ascii_lowercase();
        if !valid_plugin_id(&id) {
            return Err(format!(
                "원격 인덱스 revoked에 잘못된 플러그인 id가 있습니다: '{id}' (소문자·숫자·-, 2~64자)"
            ));
        }
        if builtin_ids.iter().any(|builtin| builtin == &id) {
            return Err(format!(
                "원격 인덱스 revoked에 내장 플러그인 id가 있습니다: {id}"
            ));
        }
        if revoked_seen.insert(id.clone()) {
            revoked_plugins.push(id);
        }
    }
    index.revoked = revoked_plugins;
    // Publisher delegations: publisher id, valid minisign `.pub`, non-empty
    // signature shape; pubkey/signature are canonicalized (single-line
    // base64) so the signed message and cached index round-trip stably.
    if index.delegations.len() > MAX_DELEGATIONS {
        return Err(format!(
            "원격 인덱스의 delegations가 너무 많습니다 ({}개 > 최대 {MAX_DELEGATIONS}개)",
            index.delegations.len()
        ));
    }
    let mut delegations: Vec<PublisherDelegation> = Vec::new();
    let mut delegated_publishers: BTreeSet<String> = BTreeSet::new();
    let mut seen_delegations: BTreeSet<(String, [u8; 8])> = BTreeSet::new();
    for mut delegation in index.delegations {
        delegation.publisher = delegation.publisher.trim().to_string();
        if !valid_plugin_id(&delegation.publisher) {
            return Err(format!(
                "원격 인덱스 delegations의 publisher가 올바르지 않습니다: '{}' (소문자·숫자·-, 2~64자)",
                delegation.publisher
            ));
        }
        let pubkey_text = decode_base64_text(delegation.pubkey.trim()).map_err(|error| {
            format!(
                "게시자 '{}' 위임 공개 키 오류: {error}",
                delegation.publisher
            )
        })?;
        PublicKey::decode(&pubkey_text).map_err(|error| {
            format!(
                "게시자 '{}' 위임 공개 키 파싱 실패: {error}",
                delegation.publisher
            )
        })?;
        delegation.pubkey =
            base64::engine::general_purpose::STANDARD.encode(pubkey_text.as_bytes());
        let key_id = public_key_id(&delegation.pubkey)
            .map_err(|error| format!("게시자 '{}' 위임 공개 키: {error}", delegation.publisher))?;
        if !seen_delegations.insert((delegation.publisher.clone(), key_id)) {
            return Err(format!(
                "원격 인덱스 delegations에 중복된 키가 있습니다: 게시자 '{}' 키 {}",
                delegation.publisher,
                format_key_id(&key_id)
            ));
        }
        delegation.signature = delegation.signature.trim().to_string();
        if delegation.signature.is_empty() {
            return Err(format!(
                "게시자 '{}' 위임에 signature가 없습니다",
                delegation.publisher
            ));
        }
        let signature_text = decode_base64_text(&delegation.signature).map_err(|error| {
            format!(
                "게시자 '{}' 위임 signature 오류: {error}",
                delegation.publisher
            )
        })?;
        Signature::decode(&signature_text).map_err(|error| {
            format!(
                "게시자 '{}' 위임 signature가 올바른 minisign 서명이 아닙니다: {error}",
                delegation.publisher
            )
        })?;
        delegation.signature =
            base64::engine::general_purpose::STANDARD.encode(signature_text.as_bytes());
        delegated_publishers.insert(delegation.publisher.clone());
        delegations.push(delegation);
    }
    index.delegations = delegations;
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
        entry.publisher = entry.publisher.trim().to_string();
        if !entry.publisher.is_empty() {
            if !valid_plugin_id(&entry.publisher) {
                return Err(format!(
                    "플러그인 '{}'의 publisher가 올바르지 않습니다: '{}' (소문자·숫자·-, 2~64자)",
                    entry.id, entry.publisher
                ));
            }
            if !delegated_publishers.contains(&entry.publisher) {
                return Err(format!(
                    "플러그인 '{}'의 publisher '{}'에 대한 위임이 delegations에 없습니다",
                    entry.id, entry.publisher
                ));
            }
        }
        entry.kind = entry.kind.trim().to_ascii_lowercase();
        if !PLUGIN_KINDS.contains(&entry.kind.as_str()) {
            return Err(format!(
                "플러그인 '{}'의 kind가 지원되지 않습니다: '{}' (dsp/visualizer/action/vumeter/tool)",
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
        entry.signature = entry.signature.trim().to_string();
        if !entry.signature.is_empty() {
            let decoded = decode_base64_text(&entry.signature)
                .map_err(|error| format!("플러그인 '{}'의 signature 오류: {error}", entry.id))?;
            if let Err(error) = Signature::decode(&decoded) {
                return Err(format!(
                    "플러그인 '{}'의 signature가 올바른 minisign 서명이 아닙니다: {error}",
                    entry.id
                ));
            }
        }
        entries.push(entry);
    }
    index.plugins = entries;
    Ok(index)
}

/// First trusted minisign public key for plugin packages (see
/// [`plugin_trust`]): the first entry of `MOMSORY_GPUI_PLUGIN_PUBKEY`, else
/// the updater key (`MOMSORY_UPDATER_PUBKEY` / the Tauri config pubkey).
#[allow(dead_code)]
pub fn configured_public_key() -> String {
    std::env::var(PUBKEY_ENV)
        .ok()
        .and_then(|value| split_key_list(&value).into_iter().next())
        .unwrap_or_else(crate::updater::configured_public_key)
}

/// Trust configuration for plugin package signatures: trusted minisign
/// public keys (base64 `.pub` values) and revoked key ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginTrust {
    pub keys: Vec<String>,
    pub revoked: Vec<[u8; 8]>,
}

impl PluginTrust {
    /// Trust with a single key and nothing revoked.
    #[allow(dead_code)]
    pub fn single(pubkey_b64: &str) -> Self {
        Self {
            keys: vec![pubkey_b64.to_string()],
            revoked: Vec::new(),
        }
    }
}

/// Splits a comma / whitespace separated environment value into non-empty
/// tokens.
fn split_key_list(value: &str) -> Vec<String> {
    value
        .split(|ch: char| ch == ',' || ch.is_whitespace())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// Base64-decodes the second line of a base64-wrapped minisign text (the
/// binary `algorithm || key_id || …` blob) into bytes.
fn decode_minisign_blob(
    encoded: &str,
    what: &str,
    base64_line_missing: &str,
) -> Result<Vec<u8>, String> {
    let text = decode_base64_text(encoded).map_err(|error| format!("{what}: {error}"))?;
    let line = text
        .lines()
        .nth(1)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .ok_or_else(|| base64_line_missing.to_string())?;
    let blob = base64::engine::general_purpose::STANDARD
        .decode(line.as_bytes())
        .map_err(|error| format!("{what} base64 오류: {error}"))?;
    if blob.len() < 10 {
        return Err(format!("{what}이(가) 너무 짧습니다"));
    }
    Ok(blob)
}

/// 8-byte minisign key id of a base64-wrapped `.pub` value (bytes 2..10 of
/// the decoded public key blob).
pub fn public_key_id(pubkey_b64: &str) -> Result<[u8; 8], String> {
    let blob = decode_minisign_blob(
        pubkey_b64,
        "플러그인 공개 키",
        "플러그인 공개 키에 base64 줄이 없습니다",
    )?;
    let mut id = [0u8; 8];
    id.copy_from_slice(&blob[2..10]);
    Ok(id)
}

/// 8-byte minisign key id carried by a base64-wrapped `.sig` value (bytes
/// 2..10 of the decoded signature blob); the key with the same id verifies it.
pub fn signature_key_id(signature_b64: &str) -> Result<[u8; 8], String> {
    let blob = decode_minisign_blob(
        signature_b64,
        "플러그인 서명",
        "플러그인 서명에 base64 줄이 없습니다",
    )?;
    let mut id = [0u8; 8];
    id.copy_from_slice(&blob[2..10]);
    Ok(id)
}

/// Canonical message a root-trusted key signs to delegate `pubkey_b64` to
/// `publisher`: `momsory-plugin-publisher-v1:<publisher>:<base64 .pub>`.
/// `pubkey_b64` is the canonical (single-line, whitespace-free) base64 of the
/// minisign `.pub` text produced by [`parse_index`].
pub fn delegation_message(publisher: &str, pubkey_b64: &str) -> Vec<u8> {
    format!("momsory-plugin-publisher-v1:{publisher}:{pubkey_b64}").into_bytes()
}

/// Uppercase 16-hex key id (e.g. `BB1B3CE9697AED5A`), as printed by minisign.
pub fn format_key_id(id: &[u8; 8]) -> String {
    id.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Parses a 16-hex-digit key id (case-insensitive).
fn parse_key_id_hex(token: &str) -> Option<[u8; 8]> {
    if token.len() != 16 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0u8; 8];
    for (index, pair) in token.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(pair).ok()?;
        id[index] = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(id)
}

/// Resolves the plugin signature trust from the environment:
/// * **trusted keys** — `MOMSORY_GPUI_PLUGIN_PUBKEY`: one base64 `.pub` value
///   or several separated by commas / whitespace (key rotation: a package is
///   accepted when its signature's key id matches any trusted key). When the
///   variable is unset or empty the updater key
///   (`MOMSORY_UPDATER_PUBKEY` / the Tauri config pubkey) is used. Every key
///   must decode to a valid minisign public key.
/// * **revoked keys** — `MOMSORY_GPUI_PLUGIN_REVOKED_KEYS`: comma/whitespace
///   separated 16-hex key ids or base64 `.pub` values (their key id is used).
///   Revoked ids are removed from the trusted keys and reported specially
///   during verification, even when the key is still listed or is the
///   built-in default.
///
/// Malformed key or revocation entries are errors (fail closed).
pub fn plugin_trust() -> Result<PluginTrust, String> {
    let mut key_tokens = std::env::var(PUBKEY_ENV)
        .ok()
        .map(|value| split_key_list(&value))
        .unwrap_or_default();
    if key_tokens.is_empty() {
        key_tokens.push(crate::updater::configured_public_key());
    }
    let mut keys: Vec<String> = Vec::new();
    for token in key_tokens {
        let text =
            decode_base64_text(&token).map_err(|error| format!("플러그인 공개 키: {error}"))?;
        PublicKey::decode(&text).map_err(|error| format!("플러그인 공개 키 파싱 실패: {error}"))?;
        if !keys.contains(&token) {
            keys.push(token);
        }
    }
    let mut revoked: Vec<[u8; 8]> = Vec::new();
    if let Ok(value) = std::env::var(REVOKED_KEYS_ENV) {
        for token in split_key_list(&value) {
            let id = parse_revoked_key_token(&token)
                .map_err(|error| format!("{REVOKED_KEYS_ENV}: {error}"))?;
            if !revoked.contains(&id) {
                revoked.push(id);
            }
        }
    }
    keys.retain(|key| {
        public_key_id(key)
            .map(|id| !revoked.contains(&id))
            .unwrap_or(false)
    });
    Ok(PluginTrust { keys, revoked })
}

/// Parses one revoked-key token: a 16-hex-digit key id (any case) or a
/// base64-wrapped `.pub` value (its key id is used).
fn parse_revoked_key_token(token: &str) -> Result<[u8; 8], String> {
    let token = token.trim();
    if let Some(id) = parse_key_id_hex(token) {
        return Ok(id);
    }
    public_key_id(token).map_err(|error| {
        let shown: String = token.chars().take(24).collect();
        format!(
            "폐기된 서명 키 항목 '{shown}{}'을(를) 해석할 수 없습니다 (16자리 hex 키 ID 또는 base64 .pub 값이어야 합니다): {error}",
            if token.chars().count() > 24 { "…" } else { "" }
        )
    })
}

/// [`plugin_trust`] extended with the key ids revoked by the remote index
/// (`revokedKeys`): tokens are validated the same way (16-hex id or `.pub`
/// value), merged with the environment revocations (deduplicated) and removed
/// from the trusted keys. A malformed index entry is an error (fail closed).
pub fn plugin_trust_with_revoked(index_revoked: &[String]) -> Result<PluginTrust, String> {
    let mut trust = plugin_trust()?;
    for token in index_revoked {
        let id = parse_revoked_key_token(token)
            .map_err(|error| format!("원격 인덱스 revokedKeys: {error}"))?;
        if !trust.revoked.contains(&id) {
            trust.revoked.push(id);
        }
    }
    trust.keys.retain(|key| {
        public_key_id(key)
            .map(|id| !trust.revoked.contains(&id))
            .unwrap_or(false)
    });
    Ok(trust)
}

/// Resolves the effective trust for a plugin entry published by `publisher`:
/// the root keys plus every key delegated to `publisher` by root-signed
/// delegation records. Delegations are verified fail-closed:
/// * every delegation for `publisher` must be signed by a root key whose key
///   id matches the delegation signature; a revoked signer, an unknown signer
///   or a bad signature is an error;
/// * a delegated key whose id is revoked stays out of the trusted keys (a
///   package signed by it is then rejected as revoked);
/// * no delegation at all for a non-empty `publisher` is an error.
///
/// Delegations for other publishers are ignored here, so a key delegated to
/// one publisher cannot verify another publisher's packages. An empty
/// `publisher` keeps the root trust unchanged.
pub fn trust_for_publisher(
    publisher: &str,
    delegations: &[PublisherDelegation],
    root: &PluginTrust,
) -> Result<PluginTrust, String> {
    if publisher.is_empty() {
        return Ok(root.clone());
    }
    let matching: Vec<&PublisherDelegation> = delegations
        .iter()
        .filter(|delegation| delegation.publisher == publisher)
        .collect();
    if matching.is_empty() {
        return Err(format!(
            "플러그인 게시자 '{publisher}'에 대한 위임이 인덱스에 없습니다"
        ));
    }
    let mut keys = root.keys.clone();
    for delegation in matching {
        let signer_id = signature_key_id(&delegation.signature)
            .map_err(|error| format!("게시자 '{publisher}' 위임 서명 오류: {error}"))?;
        if root.revoked.contains(&signer_id) {
            return Err(format!(
                "게시자 '{publisher}' 위임 서명 키 {}가 폐기되었습니다 — 다른 키로 서명된 위임을 사용하세요",
                format_key_id(&signer_id)
            ));
        }
        let Some(root_key) = root
            .keys
            .iter()
            .find(|key| public_key_id(key).ok() == Some(signer_id))
        else {
            return Err(format!(
                "게시자 '{publisher}' 위임 서명 검증 실패: 서명 키 ID {}와 일치하는 루트 신뢰 키가 없습니다",
                format_key_id(&signer_id)
            ));
        };
        let message = delegation_message(publisher, &delegation.pubkey);
        verify_plugin_signature(&message, &delegation.signature, root_key)
            .map_err(|error| format!("게시자 '{publisher}' 위임 서명 검증 실패: {error}"))?;
        let key_id = public_key_id(&delegation.pubkey)
            .map_err(|error| format!("게시자 '{publisher}' 위임 공개 키: {error}"))?;
        if root.revoked.contains(&key_id) {
            continue;
        }
        if !keys.contains(&delegation.pubkey) {
            keys.push(delegation.pubkey.clone());
        }
    }
    Ok(PluginTrust {
        keys,
        revoked: root.revoked.clone(),
    })
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

/// Whether unsigned plugin packages are rejected
/// (`MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNATURE=1|true|yes|on`).
pub fn require_signature() -> bool {
    env_flag(REQUIRE_SIGNATURE_ENV)
}

/// Whether signatures without a `version:` trusted-comment field are rejected
/// (`MOMSORY_GPUI_PLUGIN_REQUIRE_SIGNED_VERSION=1|true|yes|on`).
pub fn require_signed_version() -> bool {
    env_flag(REQUIRE_SIGNED_VERSION_ENV)
}

/// Decodes a base64-wrapped minisign text value (whitespace is ignored).
fn decode_base64_text(encoded: &str) -> Result<String, String> {
    let cleaned: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|error| format!("base64 디코딩 실패: {error}"))?;
    String::from_utf8(bytes).map_err(|_| "base64 내용이 UTF-8 텍스트가 아닙니다".to_string())
}

/// Verifies `zip` against a base64-wrapped minisign `.sig` and `.pub`
/// (legacy Ed25519 signatures accepted, like the updater) and returns the
/// signature's trusted comment.
pub fn verify_plugin_signature(
    zip: &[u8],
    signature_b64: &str,
    pubkey_b64: &str,
) -> Result<String, String> {
    let pub_text =
        decode_base64_text(pubkey_b64).map_err(|error| format!("플러그인 공개 키: {error}"))?;
    let public_key = PublicKey::decode(&pub_text)
        .map_err(|error| format!("플러그인 공개 키 파싱 실패: {error}"))?;
    let signature_text =
        decode_base64_text(signature_b64).map_err(|error| format!("플러그인 서명: {error}"))?;
    let signature = Signature::decode(&signature_text)
        .map_err(|error| format!("플러그인 서명 파싱 실패: {error}"))?;
    public_key
        .verify(zip, &signature, true)
        .map_err(|error| format!("플러그인 서명 검증 실패: {error}"))?;
    Ok(signature.trusted_comment().to_string())
}

/// Checks the `version:` field of a plugin signature's trusted comment
/// against the index version (leading `v` ignored). Older signatures without
/// the field are accepted unless `require_version` is set.
pub fn verify_plugin_signed_version(
    trusted_comment: &str,
    index_version: &str,
    require_version: bool,
) -> Result<(), String> {
    let signed = trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(signed) = signed else {
        return if require_version {
            Err("플러그인 서명에 버전 정보(version:)가 없습니다".to_string())
        } else {
            Ok(())
        };
    };
    let normalized = |version: &str| version.trim().trim_start_matches(['v', 'V']).to_string();
    if normalized(signed) == normalized(index_version) {
        Ok(())
    } else {
        Err(format!(
            "서명된 플러그인 버전({signed})이 인덱스 버전({index_version})과 다릅니다"
        ))
    }
}

/// Verifies a downloaded plugin ZIP against its index entry: optional SHA-256
/// first, then the optional minisign `signature` (version-bound through its
/// trusted comment). Returns `Ok(true)` when a signature was present and
/// verified, `Ok(false)` for an unsigned package (allowed unless
/// `require_signature` is set).
///
/// With multiple trusted keys (key rotation) the signature's key id selects
/// the key: a revoked key id is rejected with `…서명 키 <ID>가 폐기되었습니다`,
/// and a key id matching no trusted key with `…일치하는 신뢰 키가 없습니다`.
pub fn verify_plugin_package(
    entry: &RemotePluginEntry,
    zip: &[u8],
    trust: &PluginTrust,
    require_signature: bool,
    require_signed_version: bool,
) -> Result<bool, String> {
    if !entry.sha256.is_empty() {
        let actual = sha256_hex(zip);
        if !actual.eq_ignore_ascii_case(&entry.sha256) {
            return Err(format!(
                "플러그인 ZIP 해시가 인덱스와 다릅니다: 받음 {}… · 기대 {}…",
                &actual[..12],
                &entry.sha256[..entry.sha256.len().min(12)]
            ));
        }
    }
    if entry.signature.is_empty() {
        if require_signature {
            return Err(format!(
                "플러그인 '{}' v{}에는 minisign 서명이 없습니다",
                entry.id, entry.version
            ));
        }
        return Ok(false);
    }
    let key_id = signature_key_id(&entry.signature)?;
    if trust.revoked.contains(&key_id) {
        return Err(format!(
            "플러그인 서명 키 {}가 폐기되었습니다 — 다른 키로 서명된 패키지를 사용하세요",
            format_key_id(&key_id)
        ));
    }
    if trust.keys.is_empty() {
        return Err(format!(
            "플러그인 서명 검증 실패: 신뢰하는 공개 키가 없습니다 (서명 키 {})",
            format_key_id(&key_id)
        ));
    }
    let Some(key) = trust
        .keys
        .iter()
        .find(|key| public_key_id(key).ok() == Some(key_id))
    else {
        return Err(format!(
            "플러그인 서명 검증 실패: 서명 키 ID {}와 일치하는 신뢰 키가 없습니다 (신뢰 키 {}개)",
            format_key_id(&key_id),
            trust.keys.len()
        ));
    };
    let trusted_comment = verify_plugin_signature(zip, &entry.signature, key)?;
    verify_plugin_signed_version(&trusted_comment, &entry.version, require_signed_version)?;
    Ok(true)
}

/// [`verify_plugin_package`] with publisher delegation support: resolves the
/// effective trust through [`trust_for_publisher`] (root keys + the keys
/// delegated to `entry.publisher`), then applies the same hash / signature /
/// version checks. Entries without a `publisher` behave exactly like
/// [`verify_plugin_package`].
pub fn verify_plugin_package_with_delegations(
    entry: &RemotePluginEntry,
    zip: &[u8],
    root: &PluginTrust,
    delegations: &[PublisherDelegation],
    require_signature: bool,
    require_signed_version: bool,
) -> Result<bool, String> {
    let trust = trust_for_publisher(&entry.publisher, delegations, root)?;
    verify_plugin_package(
        entry,
        zip,
        &trust,
        require_signature,
        require_signed_version,
    )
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
#[allow(dead_code)]
pub fn fetch_index(url: &str, plugins_dir: &Path) -> Result<IndexFetch, String> {
    fetch_index_cancellable(url, plugins_dir, None)
}

/// Like [`fetch_index`], but abortable: a cancelled fetch returns the
/// [`remote_themes::is_cancelled_error`] error without falling back to the
/// offline cache.
pub fn fetch_index_cancellable(
    url: &str,
    plugins_dir: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<IndexFetch, String> {
    let fetched =
        remote_themes::http_get_cancellable(url, MAX_INDEX_BYTES, cancel).and_then(|bytes| {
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
        Err(error) if remote_themes::is_cancelled_error(&error) => Err(error),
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

/// Which remote plugin package was installed from the market, and at which
/// version and ZIP SHA-256. Stored in `<config>/plugin-gallery/installed.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct InstalledPluginMeta {
    pub version: String,
    pub sha256: String,
}

/// How a remote plugin entry relates to the locally installed user plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginInstallState {
    NotInstalled,
    /// Installed at the same (or newer) manifest version and the same ZIP hash
    /// when both sides record one.
    Installed,
    /// Installed, but the index offers a newer version or a different ZIP
    /// SHA-256 at the same version.
    UpdateAvailable,
}

pub(crate) fn installed_meta_path(plugins_dir: &Path) -> PathBuf {
    cache_dir(plugins_dir).join("installed.json")
}

/// Loads `<config>/plugin-gallery/installed.json`; missing or corrupt files
/// read as an empty map (install metadata is advisory only).
pub fn load_installed(plugins_dir: &Path) -> BTreeMap<String, InstalledPluginMeta> {
    let Ok(bytes) = fs::read(installed_meta_path(plugins_dir)) else {
        return BTreeMap::new();
    };
    if bytes.len() > 256 * 1024 {
        return BTreeMap::new();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Writes the installed-plugin metadata map atomically (temp file + rename in
/// the gallery cache folder).
pub fn save_installed(
    plugins_dir: &Path,
    map: &BTreeMap<String, InstalledPluginMeta>,
) -> Result<(), String> {
    let dir = cache_dir(plugins_dir);
    fs::create_dir_all(&dir)
        .map_err(|error| format!("플러그인 설치 기록 폴더를 만들지 못했습니다: {error}"))?;
    let bytes = serde_json::to_vec_pretty(map)
        .map_err(|error| format!("플러그인 설치 기록 직렬화 실패: {error}"))?;
    let path = installed_meta_path(plugins_dir);
    let temp = dir.join(format!(".installed-{}.tmp", std::process::id()));
    fs::write(&temp, bytes).map_err(|error| format!("플러그인 설치 기록 쓰기 실패: {error}"))?;
    fs::rename(&temp, &path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("플러그인 설치 기록 저장 실패: {error}")
    })
}

/// Records a successful install of `id` at `version` with the actual ZIP
/// `sha256`, returning the reloaded metadata map.
pub fn record_installed(
    plugins_dir: &Path,
    id: &str,
    version: &str,
    sha256: &str,
) -> Result<BTreeMap<String, InstalledPluginMeta>, String> {
    let mut map = load_installed(plugins_dir);
    map.insert(
        id.to_string(),
        InstalledPluginMeta {
            version: version.trim().trim_start_matches(['v', 'V']).to_string(),
            sha256: sha256.trim().to_ascii_lowercase(),
        },
    );
    save_installed(plugins_dir, &map)?;
    Ok(map)
}

/// Forgets the install record for `id` (called when the user removes the
/// plugin). A missing record is not an error; the file is only rewritten when
/// something changed.
pub fn forget_installed(
    plugins_dir: &Path,
    id: &str,
) -> Result<BTreeMap<String, InstalledPluginMeta>, String> {
    let mut map = load_installed(plugins_dir);
    if map.remove(id).is_some() {
        save_installed(plugins_dir, &map)?;
    }
    Ok(map)
}

/// Drops install records whose plugin id is not in `keep` (user plugins that
/// are still present locally) and rewrites `installed.json` only when
/// something was removed. Returns the pruned map and how many records were
/// dropped. Called on marketplace refresh so records left behind by plugin
/// folders removed outside the app do not survive.
pub fn prune_installed(
    plugins_dir: &Path,
    keep: &BTreeSet<String>,
) -> Result<(BTreeMap<String, InstalledPluginMeta>, usize), String> {
    let mut map = load_installed(plugins_dir);
    let before = map.len();
    map.retain(|id, _| keep.contains(id));
    let removed = before - map.len();
    if removed > 0 {
        save_installed(plugins_dir, &map)?;
    }
    Ok((map, removed))
}

/// Decides what the Plugin Market should offer for `entry`.
/// `installed_version` is the manifest version of the installed user plugin
/// (`None` = not installed locally); `meta` is the recorded install metadata
/// from [`load_installed`] (may be `None` for plugins installed before
/// install tracking existed or copied in by hand).
pub fn plugin_install_state(
    entry: &RemotePluginEntry,
    installed_version: Option<&str>,
    meta: Option<&InstalledPluginMeta>,
) -> PluginInstallState {
    let Some(local_version) = installed_version else {
        return PluginInstallState::NotInstalled;
    };
    let version_order = if entry.version.is_empty() || local_version.is_empty() {
        std::cmp::Ordering::Equal
    } else {
        crate::updater::compare_versions(&entry.version, local_version)
    };
    let hash_changed = !entry.sha256.is_empty()
        && meta.is_some_and(|meta| {
            !meta.sha256.is_empty() && !entry.sha256.eq_ignore_ascii_case(&meta.sha256)
        });
    if version_order == std::cmp::Ordering::Greater
        || (version_order == std::cmp::Ordering::Equal && hash_changed)
    {
        PluginInstallState::UpdateAvailable
    } else {
        PluginInstallState::Installed
    }
}

/// True when `<plugins_dir>/<id>/` already holds files but the gallery has no
/// install record for `id`: a manually installed / foreign plugin folder that
/// `install_user_plugin_files` would move aside and delete. A missing folder,
/// an empty folder and a gallery-managed folder (install record present) are
/// not conflicts; a non-folder path at `<plugins_dir>/<id>` counts as one.
pub fn unmanaged_plugin_conflict(
    plugins_dir: &Path,
    id: &str,
    installed: &BTreeMap<String, InstalledPluginMeta>,
) -> bool {
    if installed.contains_key(id) {
        return false;
    }
    let dir = plugins_dir.join(id);
    if !dir.exists() {
        return false;
    }
    if !dir.is_dir() {
        return true;
    }
    match fs::read_dir(&dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => true,
    }
}

/// Error returned by the remote plugin install write path when an unmanaged
/// local folder appeared between the UI overwrite gate and the install.
pub fn unmanaged_plugin_overwrite_error(id: &str) -> String {
    format!(
        "같은 id의 로컬 플러그인 폴더가 이미 있습니다: {id} — 덮어쓰려면 '덮어쓰기 확인'을 한 번 더 누르세요"
    )
}

/// A verified remote plugin package: the unpacked files, the ZIP SHA-256 and
/// whether the ZIP carried a minisign signature that verified against the
/// configured key.
#[derive(Clone, Debug)]
pub struct PluginPackage {
    pub files: BTreeMap<String, Vec<u8>>,
    pub signed: bool,
    pub sha256: String,
}

/// Downloads the plugin ZIP for `entry`, verifies `sha256` and the minisign
/// `signature` (see [`verify_plugin_package_with_delegations`]) against the
/// root trust resolved by [`plugin_trust_with_revoked`] (`index_revoked` = the
/// index's `revokedKeys`) plus the publisher keys delegated by
/// `delegations`, and returns the unpacked `relative path -> bytes` map ready
/// for `AppCore::install_user_plugin`.
#[allow(dead_code)]
pub fn fetch_plugin_package(
    index_url: &str,
    entry: &RemotePluginEntry,
    index_revoked: &[String],
    delegations: &[PublisherDelegation],
) -> Result<PluginPackage, String> {
    fetch_plugin_package_cancellable(index_url, entry, index_revoked, delegations, None)
}

/// Like [`fetch_plugin_package`], but abortable: once `cancel` is set the ZIP
/// download stops between socket reads and returns an [`is_cancelled_error`]
/// error without unpacking or verifying anything.
pub fn fetch_plugin_package_cancellable(
    index_url: &str,
    entry: &RemotePluginEntry,
    index_revoked: &[String],
    delegations: &[PublisherDelegation],
    cancel: Option<&AtomicBool>,
) -> Result<PluginPackage, String> {
    let url = remote_themes::resolve_theme_url(index_url, &entry.file)
        .map_err(|error| format!("플러그인 파일 URL 오류: {error}"))?;
    let bytes = remote_themes::http_get_cancellable(&url, MAX_PLUGIN_ZIP_BYTES, cancel)?;
    let trust = plugin_trust_with_revoked(index_revoked)?;
    let signed = verify_plugin_package_with_delegations(
        entry,
        &bytes,
        &trust,
        delegations,
        require_signature(),
        require_signed_version(),
    )?;
    let files = extract_plugin_zip(&bytes)?;
    Ok(PluginPackage {
        files,
        signed,
        sha256: sha256_hex(&bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        InstalledPluginMeta, MAX_PLUGIN_ZIP_BYTES, MAX_REVOKED_PLUGINS, PluginInstallState,
        RemotePluginEntry, cache_dir, extract_plugin_zip, fetch_index, fetch_plugin_package,
        forget_installed, installed_meta_path, load_cached_index, load_installed, parse_index,
        plugin_install_state, prune_installed, record_installed, resolve_index_url,
        save_cached_index, sha256_hex, valid_plugin_id,
    };
    use base64::Engine as _;
    use std::fs;
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// Serializes the tests that mutate signature-related environment
    /// variables (`PUBKEY_ENV`, `REVOKED_KEYS_ENV`, the updater key) so they
    /// cannot observe each other's temporary values under parallel execution.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const VEC_ROOT: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDZBOUM5Q0IzQTZDNkZDRTAKUldScW5KeXpwc2I4NENjSkRPdVdYQ2FSQVVtZU04aDFLS2RqblVVN0tvZ0swM1lLN1paNXN4TGMK";
    const VEC_ACME_A: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk4MUQyNUNGRjNFODk2NzMKUldTWUhTWFA4K2lXY3hxWHExVGNsOXd5Q3p2bkExRTZhRXVTMkluaURqazJKMHFZR1FVOThXQVIK";
    const VEC_BETA_B: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDhFQzBBMkUyMDlCRjkzNjYKUldTT3dLTGlDYitUWmxYNmpEakEzcEtmaERtWmppcGZVRVRqeGl0MXpBTlZQb0J6cTVxVmpubngK";
    const VEC_ACME_C: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk2MERFODU3MTEwRDJENEEKUldTV0RlaFhFUTB0U3A3bUFEcVgyb2l0MitzME52L2xEdFcrTFlnaVZTUHhSUTkvOWdiVmlmRVkK";
    const VEC_OUTSIDER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDQ3RjM0Qzc0QjQwRjBEMEQKUldSSDgweDB0QThORFhzTGpxYlJRcm8yeFduYnZENkNuZzNIb21rMW9wRm8rVjg1MCs0em9kNGQK";
    const VEC_DELEGATION_ACME_A: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgcm9vdApSV1Jxbkp5enBzYjg0RVZEMjNHSEhzTUhJL2RwN1dnOFlzSDY0NFR1cFdoWnVockFjZGU3VGs3SzNxRmhwano5U0c1WGZSUXA3TFZzWXF0MG5RQnJ2Ri9KUE55OTVMZHo1QTA9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjE3MDAwMDAxMDAJZmlsZTpkZWxlZ2F0aW9uOmFjbWUKbVVYL0szUGVzaWUyVHI0Q3UwVXMwMmgvS0FsYnJWdVZGNDBsaGwwcmc4WDU5YTIzUVZUY1N1L0NHaEI1RjVjVDl5aGtiblpJZEYrQUlQS0pUQXArREE9PQo=";
    const VEC_DELEGATION_BETA_B: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgcm9vdApSV1Jxbkp5enBzYjg0SzV5bUFHN2RjUzNLMVNWYjBKKzhFMWxDcnE1ZlB4Q2RiWEdzdURqWmt4Q1RZeEREckhiampSenJRcmNLdXE0SVNhMktPZE95eHZwRjRXWWlUV1RkUUE9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjE3MDAwMDAxMDEJZmlsZTpkZWxlZ2F0aW9uOmJldGEKT3I2b0FkQit6STVHVTUyRGJLck9ISWxmc1p6S1B0M1FoekRXVVQzMnpMdys1emVpRk01YlFvVmJ4SFlsWnpUTEJYUjQ2Z0pjRG1TRzZ5RVE3QUVIQmc9PQo=";
    const VEC_DELEGATION_ACME_C: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgcm9vdApSV1Jxbkp5enBzYjg0SGkvdFhjczRjZmYzSWpNV1o5ZnFBYnVORlJDdTBVcTRDUEMwTlRwQU8zcEQ5L2ZQTTRmOTlpR21KVDlOUjdoTHA2eUYyL3RBaUk4ZjRzcWRNbGJ1QWM9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjE3MDAwMDAxMDIJZmlsZTpkZWxlZ2F0aW9uOmFjbWUKaE9hclNieG00Q3R0NEtaOTUveUQ3ZnZ0WXBRYWkwZ05YRXR6cmtkZVdUVlNrWXNiTEczNFUvSTVZVXo0SlcxdDFNYnI5dnFnMXdodEY2Sk54NEplQWc9PQo=";
    const VEC_DELEGATION_ACME_B_BY_OUTSIDER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgb3V0c2lkZXIKUldSSDgweDB0QThORFJtekhGcDVwc1JXUWV5TlNuUEZMSTJFbjlBMmZWZGZBYWlodGlOMlRvU0RpWXVua0pxbkt1Q0piSTAxaWxGZjMxMWN4ZzMzWDE5NmNpY0l3VVp2MXdFPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzAwMDAwMTAzCWZpbGU6ZGVsZWdhdGlvbjphY21lCk1aUVJtbzVHek5qeFU1VFozU1EwTXJVS2U1RzNadFlGTytSSEZyamZzc1I3U3NHYUliZmtFUEhVSU5VMXpFQVRNYVlZbXJoK0Q4WDVFTXZvTzlQV0F3PT0K";
    const VEC_PKG_ROOT: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgcm9vdApSV1Jxbkp5enBzYjg0RXBaSDVMcWF5TDR6eXA2Um1jeTZ0ektwdCt5M0N2MkdhTkdDNjdlZDd3SDJ3MFpsLzdsZFRPd1IwSjRla2dqK0hrUnJMbFordTErSjR4ZC9STHQrQVk9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjE3MDAwMDAyMDAJZmlsZTp0ZXN0CXZlcnNpb246MS4wLjAKVy85cUVjSCtrWUlCNkRIWU01aWRpYmxzdjdPZDgrMGs3UEJ1VmdkQmRzWXh5SE5yaWNaU2IwMUR4OTMvODJocVlDT3FFdTlXOHFReGw3NkxyWjdlRHc9PQo=";
    const VEC_PKG_ACME_A: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgYWNtZS1hClJXU1lIU1hQOCtpV2MxcVhVZE9pcFI5bFZVQ2UycWc2SWJ0MDJSTk5NbDloazltNGw5T0Z1OWduWjNRWFZkMWozYVVHLy92WlNhU3k4K3N3WFJVS2hrUXNJU2xhQUcxMGdBMD0KdHJ1c3RlZCBjb21tZW50OiB0aW1lc3RhbXA6MTcwMDAwMDIwMAlmaWxlOnRlc3QJdmVyc2lvbjoxLjAuMApGcnR3MFFaaGFMaE1DQUlySmdlcHdocVZMc2tadEQycWVOaE9hNnVHQVJpN0prcnkwVjdLamFsVk0yR2ZWQUlIZnNUbUVnT24vQTZhNkVmWGlibDZCUT09Cg==";
    const VEC_PKG_BETA_B: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgYmV0YS1iClJXU093S0xpQ2IrVFp1MlkxdEM5QVpnMURZQTFWK0RhclVBZlF3ZllUdVQxcUJoM3l3VDlvUkQycW95a3dBTEhpZEc0cHBMakJsMlBaZ0dPRDlQOHhKdU42UlpHNWFwUVFRaz0KdHJ1c3RlZCBjb21tZW50OiB0aW1lc3RhbXA6MTcwMDAwMDIwMAlmaWxlOnRlc3QJdmVyc2lvbjoxLjAuMApsWTkwaVJLVFdZbkZsUTNZRThmalU3U1FrZExMbzZlNUhQV1dLaXFUSWJENHJ2S3RHemhOQXhvZGx3NkJxNDI2UlRONjEyQ0tRYUFWcm9JMjJXd2VDdz09Cg==";
    const VEC_PKG_ACME_C: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgYWNtZS1jClJXU1dEZWhYRVEwdFNqeXgzeG5oN3dpM2o4a2crdXB0RkpjcEhTeGEzeE5xdlhUeDk1Q09Ka3JzbEdQYksvWlRFK2hKc0M0bks5N2xZK0hqTXloTGwwazBpV0pWcWJWR0NRMD0KdHJ1c3RlZCBjb21tZW50OiB0aW1lc3RhbXA6MTcwMDAwMDIwMAlmaWxlOnRlc3QJdmVyc2lvbjoxLjAuMAozWnJJdk5jTkgwSnRjYk1OejUxTVNqa2ErOWR1eHNQbkdUVUFpNzE3dlRma1dJWWZ4Vk1zbVo4TkdJdmlRbHBrK2JDcFh4TGRmdFBNWXpsNUpvUytEdz09Cg==";
    const VEC_PKG_OUTSIDER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1vbXNvcnkgdGVzdCBrZXkgb3V0c2lkZXIKUldSSDgweDB0QThORFRxaWkyK1grK1dqNitMVmUrdG9FYjE2WlV2N3Z6MEw3TE8yTUhZOUpjK080SFltTDRSS0VZREs5L0dCYWVzcXhsVU05S0R3MU1MTmFZL3ZEamE0SEFBPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzAwMDAwMjAwCWZpbGU6dGVzdAl2ZXJzaW9uOjEuMC4wCmRQR1gydVJEb2NuZlNIbFo5eWJncllodWFtNWJHVzgxUWlMcysvNDV4ZFZiWUhrM2xZNkhTQ25qQTA2Rk5UU3k4dlo1SWRNM1p2aXh6K3pZU1k3MkFBPT0K";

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
        // A UTF-8 BOM (Notepad/PowerShell-saved index) is tolerated.
        let bom = parse_index(&format!("\u{feff}{}", index_json(&"a".repeat(64))))
            .expect("BOM plugin index");
        assert_eq!(bom.plugins.len(), parsed.plugins.len());
        assert_eq!(bom.name, parsed.name);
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
        // `fetch_plugin_package` resolves its trust from the environment;
        // hold the env lock so temporary values from other tests cannot leak in.
        let _env_guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
        let package = fetch_plugin_package(&index_url, good, &[], &[]).expect("package downloads");
        assert!(!package.signed, "no signature in the index entry");
        let files = package.files;
        assert_eq!(files["plugin.json"], PLUGIN_MANIFEST.as_bytes());
        assert_eq!(files["visualizer.js"], PLUGIN_JS.as_bytes());

        // Wrong hash (signature of the package vs index) is rejected.
        let bad = &fetched.index.plugins[1];
        let error = fetch_plugin_package(&index_url, bad, &[], &[]).unwrap_err();
        assert!(error.contains("해시"), "unexpected error: {error}");

        // Missing file: HTTP 404.
        let missing = &fetched.index.plugins[2];
        let error = fetch_plugin_package(&index_url, missing, &[], &[]).unwrap_err();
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
        let error =
            fetch_plugin_package("http://127.0.0.1:9/index.json", &entry, &[], &[]).unwrap_err();
        assert!(error.contains("URL"), "unexpected error: {error}");
    }

    /// Public minisign test vector shipped in the `minisign-verify` README
    /// (signs the bytes `b"test"`), base64-wrapped like Tauri/updater values.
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
    fn plugin_signature_verification_and_version_binding() {
        use super::{verify_plugin_signature, verify_plugin_signed_version};
        let (pubkey, signature) = test_pubkey_and_signature();
        // The fixed vector signs exactly b"test" and extracts its trusted comment.
        let comment = verify_plugin_signature(b"test", &signature, &pubkey).expect("valid");
        assert_eq!(comment, "timestamp:1633700835\tfile:test\tprehashed");
        let tampered = verify_plugin_signature(b"test!", &signature, &pubkey).unwrap_err();
        assert!(tampered.contains("플러그인 서명 검증 실패"), "{tampered}");

        // A different key (different key id) and malformed base64 are rejected.
        let other_pub = "untrusted comment: minisign public key: OTHER\nRWRa7Xpp6Twbu5buj02cEspHetd/jEwd2FwK0hRiV0wmCyYOxwVZWmZN\n";
        let other_pubkey = base64::engine::general_purpose::STANDARD.encode(other_pub.as_bytes());
        assert!(verify_plugin_signature(b"test", &signature, &other_pubkey).is_err());
        assert!(verify_plugin_signature(b"test", "not-base64!!", &pubkey).is_err());
        assert!(verify_plugin_signature(b"test", &signature, "not-base64!!").is_err());
        assert!(
            verify_plugin_signature(b"test", &signature, &other_pubkey)
                .unwrap_err()
                .contains("서명")
        );

        // Version binding follows the updater rules (leading v ignored).
        let with_version = "timestamp:1700000000\tfile:plugin.zip\tversion:1.2.3";
        assert!(verify_plugin_signed_version(with_version, "1.2.3", true).is_ok());
        assert!(verify_plugin_signed_version(with_version, "v1.2.3", true).is_ok());
        assert!(verify_plugin_signed_version("version:v1.2.3", "1.2.3", true).is_ok());
        let mismatch = verify_plugin_signed_version(with_version, "1.2.4", false).unwrap_err();
        assert!(mismatch.contains("서명된 플러그인 버전"), "{mismatch}");
        assert!(verify_plugin_signed_version("timestamp:1\tfile:a", "1.0.0", false).is_ok());
        let missing =
            verify_plugin_signed_version("timestamp:1\tfile:a", "1.0.0", true).unwrap_err();
        assert!(missing.contains("버전 정보"), "{missing}");
    }

    #[test]
    fn verify_plugin_package_policy_for_signed_unsigned_and_strict_modes() {
        use super::{PluginTrust, verify_plugin_package};
        let (pubkey, signature) = test_pubkey_and_signature();
        let trust = PluginTrust::single(&pubkey);
        let sha = sha256_hex(b"test");
        let signed_entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            sha256: sha.clone(),
            signature: signature.clone(),
            ..Default::default()
        };
        // Signed package: hash + signature + trusted comment verified.
        assert_eq!(
            verify_plugin_package(&signed_entry, b"test", &trust, true, false),
            Ok(true)
        );
        assert_eq!(
            verify_plugin_package(&signed_entry, b"test", &trust, false, false),
            Ok(true)
        );
        // Tampered bytes fail the hash check first, and the signature check
        // when no hash is listed.
        let hash_error =
            verify_plugin_package(&signed_entry, b"test!", &trust, false, false).unwrap_err();
        assert!(hash_error.contains("해시"), "{hash_error}");
        let no_hash = RemotePluginEntry {
            sha256: String::new(),
            ..signed_entry.clone()
        };
        let sig_error =
            verify_plugin_package(&no_hash, b"test!", &trust, false, false).unwrap_err();
        assert!(sig_error.contains("서명 검증 실패"), "{sig_error}");
        // Wrong key fails even when the hash matches: the signature's key id
        // matches no trusted key.
        let other_pub = "untrusted comment: minisign public key: OTHER\nRWRa7Xpp6Twbu5buj02cEspHetd/jEwd2FwK0hRiV0wmCyYOxwVZWmZN\n";
        let other_pubkey = base64::engine::general_purpose::STANDARD.encode(other_pub.as_bytes());
        let other_trust = PluginTrust::single(&other_pubkey);
        let unknown =
            verify_plugin_package(&signed_entry, b"test", &other_trust, false, false).unwrap_err();
        assert!(unknown.contains("일치하는 신뢰 키가 없습니다"), "{unknown}");
        assert!(unknown.contains("서명 키 ID"), "{unknown}");
        // The test vector has no `version:` field: accepted normally, rejected
        // when strict signed-version mode is on.
        assert_eq!(
            verify_plugin_package(&signed_entry, b"test", &trust, false, true),
            Err("플러그인 서명에 버전 정보(version:)가 없습니다".to_string())
        );

        // Unsigned entry: allowed by default, rejected with require_signature.
        let unsigned = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            sha256: sha.clone(),
            ..Default::default()
        };
        assert_eq!(
            verify_plugin_package(&unsigned, b"test", &trust, false, false),
            Ok(false)
        );
        let required = verify_plugin_package(&unsigned, b"test", &trust, true, false).unwrap_err();
        assert!(required.contains("minisign 서명이 없습니다"), "{required}");
        assert!(required.contains("pulse-lines"), "{required}");

        // Malformed signature base64 in an entry (bypassing parse_index) is a
        // clean error, never a panic.
        let broken = RemotePluginEntry {
            signature: "not-base64!!".to_string(),
            ..unsigned
        };
        let error = verify_plugin_package(&broken, b"test", &trust, false, false).unwrap_err();
        assert!(error.contains("플러그인 서명"), "{error}");
    }

    #[test]
    fn plugin_key_rotation_and_revocation() {
        let _env_guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        use super::{
            PluginTrust, format_key_id, plugin_trust, public_key_id, signature_key_id,
            verify_plugin_package,
        };
        let (pubkey, signature) = test_pubkey_and_signature();
        let other_pub = "untrusted comment: minisign public key: OTHER\nRWRa7Xpp6Twbu5buj02cEspHetd/jEwd2FwK0hRiV0wmCyYOxwVZWmZN\n";
        let other_pubkey = base64::engine::general_purpose::STANDARD.encode(other_pub.as_bytes());

        // Key ids are bytes 2..10 of the decoded blobs and appear in hex.
        let key_id = public_key_id(&pubkey).expect("pubkey id");
        let sig_id = signature_key_id(&signature).expect("signature id");
        assert_eq!(key_id, sig_id, "the test vector signs with its own key");
        assert_eq!(format_key_id(&key_id).len(), 16);
        assert!(
            format_key_id(&key_id)
                .chars()
                .all(|ch| ch.is_ascii_hexdigit())
        );
        assert_ne!(key_id, public_key_id(&other_pubkey).unwrap());
        assert!(public_key_id("not-base64!!").is_err());
        assert!(signature_key_id("not-base64!!").is_err());
        assert!(public_key_id(&base64::engine::general_purpose::STANDARD.encode(b"x")).is_err());

        let signed_entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            sha256: sha256_hex(b"test"),
            signature: signature.clone(),
            ..Default::default()
        };
        // Key rotation: several trusted keys, the signature's key id picks the
        // matching one regardless of order.
        let rotated = PluginTrust {
            keys: vec![other_pubkey.clone(), pubkey.clone()],
            revoked: Vec::new(),
        };
        assert_eq!(
            verify_plugin_package(&signed_entry, b"test", &rotated, true, false),
            Ok(true)
        );
        // Revoked key: rejected even while the key is still listed as trusted,
        // with a message naming the revoked key id (not a generic mismatch).
        let revoked = PluginTrust {
            keys: vec![pubkey.clone(), other_pubkey.clone()],
            revoked: vec![key_id],
        };
        let error =
            verify_plugin_package(&signed_entry, b"test", &revoked, false, false).unwrap_err();
        assert!(
            error.contains("폐기되었습니다") && error.contains(&format_key_id(&key_id)),
            "{error}"
        );
        // All keys revoked / no trusted key at all: clean error, never a pass.
        let empty = PluginTrust {
            keys: Vec::new(),
            revoked: vec![key_id],
        };
        let error =
            verify_plugin_package(&signed_entry, b"test", &empty, false, false).unwrap_err();
        assert!(error.contains("폐기되었습니다"), "{error}");
        let empty = PluginTrust::default();
        let error =
            verify_plugin_package(&signed_entry, b"test", &empty, false, false).unwrap_err();
        assert!(error.contains("신뢰하는 공개 키가 없습니다"), "{error}");

        // Environment resolution: several keys separated by commas / newlines,
        // revocation by hex id (case-insensitive) or by `.pub` value.
        let saved = [
            super::PUBKEY_ENV,
            super::REVOKED_KEYS_ENV,
            crate::updater::PUBKEY_ENV,
        ]
        .map(|name| (name, std::env::var(name).ok()));
        unsafe {
            std::env::remove_var(super::PUBKEY_ENV);
            std::env::remove_var(super::REVOKED_KEYS_ENV);
            std::env::set_var(crate::updater::PUBKEY_ENV, &other_pubkey);
            // Unset plugin key -> updater key only.
            assert_eq!(plugin_trust().unwrap(), PluginTrust::single(&other_pubkey));
            // Multiple keys, duplicates dropped.
            let list = format!(" {other_pubkey},\n{pubkey}  {other_pubkey} ");
            std::env::set_var(super::PUBKEY_ENV, &list);
            let trust = plugin_trust().expect("rotated trust");
            assert_eq!(trust.keys, vec![other_pubkey.clone(), pubkey.clone()]);
            assert!(trust.revoked.is_empty());
            assert_eq!(
                super::configured_public_key(),
                other_pubkey,
                "first listed key"
            );
            // Revoke by lowercase hex id + by `.pub` value.
            let hex = format_key_id(&key_id).to_ascii_lowercase();
            std::env::set_var(super::REVOKED_KEYS_ENV, format!("{hex}, {pubkey}"));
            let trust = plugin_trust().expect("revoked trust");
            assert_eq!(
                trust.keys,
                vec![other_pubkey.clone()],
                "revoked key removed"
            );
            assert_eq!(trust.revoked, vec![key_id], "duplicate revocations merged");
            // Revoking every key leaves no trusted keys but keeps the ids.
            std::env::set_var(super::REVOKED_KEYS_ENV, format!("{hex}"));
            std::env::set_var(crate::updater::PUBKEY_ENV, &pubkey);
            std::env::remove_var(super::PUBKEY_ENV);
            let trust = plugin_trust().expect("default key revoked");
            assert!(trust.keys.is_empty());
            assert_eq!(trust.revoked, vec![key_id]);
            // Malformed entries fail closed.
            std::env::set_var(super::PUBKEY_ENV, "not-a-key");
            let error = plugin_trust().unwrap_err();
            assert!(error.contains("공개 키"), "{error}");
            std::env::set_var(super::PUBKEY_ENV, &pubkey);
            std::env::set_var(super::REVOKED_KEYS_ENV, "xyz");
            let error = plugin_trust().unwrap_err();
            assert!(
                error.contains("MOMSORY_GPUI_PLUGIN_REVOKED_KEYS"),
                "{error}"
            );
            for (name, value) in saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[test]
    fn index_signature_field_is_validated_and_env_overrides_resolve() {
        let _env_guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (pubkey, signature) = test_pubkey_and_signature();
        let index = serde_json::json!({
            "version": 1,
            "plugins": [
                { "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "p.zip", "signature": format!("  {signature}  ") },
                { "id": "plain-one", "version": "1.0.0", "kind": "action", "file": "a.zip" }
            ]
        })
        .to_string();
        let parsed = parse_index(&index).expect("signed and unsigned entries parse");
        assert_eq!(parsed.plugins[0].signature, signature);
        assert!(parsed.plugins[1].signature.is_empty());

        for (signature_value, needle) in [
            (serde_json::json!("not-base64!!"), "signature"),
            (
                serde_json::json!(base64::engine::general_purpose::STANDARD.encode(b"hello")),
                "minisign",
            ),
            (serde_json::json!(7), "invalid type"),
        ] {
            let bad = serde_json::json!({
                "version": 1,
                "plugins": [{ "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "p.zip", "signature": signature_value }]
            })
            .to_string();
            let error = parse_index(&bad).unwrap_err();
            assert!(
                error.contains(needle),
                "signature={signature_value}: {error}"
            );
        }

        // Env overrides: plugin pubkey falls back to the updater key, and the
        // two strict flags parse the usual boolean spellings.
        let saved = [
            super::PUBKEY_ENV,
            super::REQUIRE_SIGNATURE_ENV,
            super::REQUIRE_SIGNED_VERSION_ENV,
            crate::updater::PUBKEY_ENV,
        ]
        .map(|name| (name, std::env::var(name).ok()));
        unsafe {
            std::env::remove_var(super::PUBKEY_ENV);
            std::env::remove_var(super::REQUIRE_SIGNATURE_ENV);
            std::env::remove_var(super::REQUIRE_SIGNED_VERSION_ENV);
            std::env::set_var(crate::updater::PUBKEY_ENV, &pubkey);
            assert_eq!(
                super::configured_public_key(),
                pubkey,
                "falls back to updater key"
            );
            std::env::set_var(super::PUBKEY_ENV, "  custom-key  ");
            assert_eq!(super::configured_public_key(), "custom-key");
            assert!(!super::require_signature());
            assert!(!super::require_signed_version());
            std::env::set_var(super::REQUIRE_SIGNATURE_ENV, " TRUE ");
            std::env::set_var(super::REQUIRE_SIGNED_VERSION_ENV, "on");
            assert!(super::require_signature());
            assert!(super::require_signed_version());
            std::env::set_var(super::REQUIRE_SIGNATURE_ENV, "0");
            assert!(!super::require_signature());
            for (name, value) in saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[test]
    fn fetch_plugin_package_verifies_declared_signature_over_download() {
        let _env_guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The only signing key available in unit tests signs b"test", so a
        // real ZIP carrying that signature must be rejected as tampered:
        // proves the signature is checked against the downloaded bytes.
        let (pubkey, signature) = test_pubkey_and_signature();
        let zip_bytes = valid_zip();
        let index = format!(
            r#"{{ "version": 1, "plugins": [ {{ "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "plugins/pulse-lines.zip", "signature": "{signature}" }} ] }}"#
        );
        let index_url = spawn_server(index, zip_bytes);
        let fetched =
            fetch_index(&index_url, &temp_dir("sigfetch").join("plugins")).expect("index fetch");
        let entry = &fetched.index.plugins[0];
        let saved_pub = std::env::var(super::PUBKEY_ENV).ok();
        let saved_sig = std::env::var(super::REQUIRE_SIGNATURE_ENV).ok();
        let saved_ver = std::env::var(super::REQUIRE_SIGNED_VERSION_ENV).ok();
        unsafe {
            std::env::set_var(super::PUBKEY_ENV, &pubkey);
            std::env::remove_var(super::REQUIRE_SIGNATURE_ENV);
            std::env::remove_var(super::REQUIRE_SIGNED_VERSION_ENV);
        }
        let result = fetch_plugin_package(&index_url, entry, &[], &[]);
        // Index-carried revocation (`revokedKeys`): the same signed entry is
        // rejected as revoked before the tampered-bytes check runs.
        let revoked_list = [super::format_key_id(
            &super::public_key_id(&pubkey).expect("key id"),
        )];
        let revoked_result = fetch_plugin_package(&index_url, entry, &revoked_list, &[]);
        unsafe {
            for (name, value) in [
                (super::PUBKEY_ENV, saved_pub),
                (super::REQUIRE_SIGNATURE_ENV, saved_sig),
                (super::REQUIRE_SIGNED_VERSION_ENV, saved_ver),
            ] {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
        let error = result.expect_err("test-vector signature does not cover the ZIP");
        assert!(error.contains("플러그인 서명 검증 실패"), "{error}");
        let revoked = revoked_result.expect_err("index revocation rejects the package");
        assert!(
            revoked.contains("폐기되었습니다"),
            "unexpected error: {revoked}"
        );
        assert!(!revoked.contains("원격 인덱스 revokedKeys"), "{revoked}");
        assert!(revoked.contains(&revoked_list[0]), "{revoked}");
    }

    #[test]
    fn index_revoked_keys_are_normalized_and_merged_with_trust() {
        let _env_guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        use super::{
            format_key_id, plugin_trust_with_revoked, public_key_id, verify_plugin_package,
        };
        let (pubkey, signature) = test_pubkey_and_signature();
        let key_id = public_key_id(&pubkey).expect("key id");
        let hex = format_key_id(&key_id);
        let lower = hex.to_ascii_lowercase();

        // The index parser normalizes `revokedKeys` (hex ids any case or
        // `.pub` values) to unique uppercase key ids; absent list = empty.
        let index = serde_json::json!({
            "version": 1,
            "revokedKeys": [lower, pubkey, hex, format!("  {lower}  ")],
            "plugins": []
        })
        .to_string();
        let parsed = parse_index(&index).expect("index with revokedKeys");
        assert_eq!(parsed.revoked_keys, vec![hex.clone()]);
        let without = parse_index(r#"{"version":1,"plugins":[]}"#).expect("old index");
        assert!(without.revoked_keys.is_empty());

        // Invalid entries and limits are rejected at index parse time.
        for tokens in [
            serde_json::json!(["not-a-key-id"]),
            serde_json::json!(["0123456789ABCDEF00"]),
            serde_json::json!([123]),
        ] {
            let bad = serde_json::json!({ "version": 1, "revokedKeys": tokens, "plugins": [] })
                .to_string();
            assert!(parse_index(&bad).is_err(), "tokens={tokens}");
        }
        let malformed =
            parse_index(r#"{"version":1,"revokedKeys":["xyz"],"plugins":[]}"#).unwrap_err();
        assert!(malformed.contains("revokedKeys"), "{malformed}");
        let too_many: Vec<String> = (0..super::MAX_REVOKED_KEYS + 1)
            .map(|index| format!("{index:016X}"))
            .collect();
        let error = parse_index(
            &serde_json::json!({ "version": 1, "revokedKeys": too_many, "plugins": [] })
                .to_string(),
        )
        .unwrap_err();
        assert!(error.contains("너무 많습니다"), "{error}");

        // Merging with the environment trust: an index revocation removes the
        // key and any package signed by it is reported as revoked.
        let saved = [
            (super::PUBKEY_ENV, std::env::var(super::PUBKEY_ENV).ok()),
            (
                super::REVOKED_KEYS_ENV,
                std::env::var(super::REVOKED_KEYS_ENV).ok(),
            ),
        ];
        unsafe {
            std::env::set_var(super::PUBKEY_ENV, &pubkey);
            std::env::remove_var(super::REVOKED_KEYS_ENV);
        }
        let signed_entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            sha256: sha256_hex(b"test"),
            signature: signature.clone(),
            ..Default::default()
        };
        // No revocation: the key is trusted and the signature verifies.
        let trust = plugin_trust_with_revoked(&[]).expect("plain trust");
        assert_eq!(trust.keys, vec![pubkey.clone()]);
        assert!(trust.revoked.is_empty());
        assert_eq!(
            verify_plugin_package(&signed_entry, b"test", &trust, false, false),
            Ok(true)
        );
        // Index revocation by hex id (from parse_index output).
        let trust = plugin_trust_with_revoked(&parsed.revoked_keys).expect("index revocation");
        assert!(trust.keys.is_empty(), "revoked key removed from trust");
        assert_eq!(trust.revoked, vec![key_id]);
        let error =
            verify_plugin_package(&signed_entry, b"test", &trust, false, false).unwrap_err();
        assert!(
            error.contains("폐기되었습니다") && error.contains(&hex),
            "{error}"
        );
        // Index revocation by `.pub` value works directly too.
        let trust = plugin_trust_with_revoked(&[pubkey.clone()]).expect("pub revocation");
        assert!(trust.keys.is_empty());
        assert_eq!(trust.revoked, vec![key_id]);
        // A malformed index token is a clean error, never ignored.
        let error = plugin_trust_with_revoked(&["zzz".to_string()]).unwrap_err();
        assert!(error.contains("원격 인덱스 revokedKeys"), "{error}");
        // Environment + index revocations merge without duplicates.
        unsafe {
            std::env::set_var(super::REVOKED_KEYS_ENV, &hex);
        }
        let trust = plugin_trust_with_revoked(&parsed.revoked_keys).expect("merged revocation");
        assert_eq!(trust.revoked, vec![key_id]);
        unsafe {
            for (name, value) in saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[test]
    fn cancel_stops_plugin_index_fetch_and_package_download() {
        use super::{fetch_index_cancellable, fetch_plugin_package_cancellable, load_cached_index};
        use crate::remote_themes::{CANCELLED_ERROR, is_cancelled_error};
        use std::sync::atomic::AtomicBool;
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
                    let total = 60_000usize;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                    );
                    if stream.write_all(header.as_bytes()).is_err() {
                        return;
                    }
                    let chunk = vec![b'z'; 512];
                    for _ in 0..(total / 512) {
                        if stream.write_all(&chunk).is_err() || stream.flush().is_err() {
                            return;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                    let _ = path;
                });
            }
        });
        let root = temp_dir("cancel");
        let plugins = root.join("plugins");
        let index_url = format!("http://{addr}/slow-index.json");
        let base_url = format!("http://{addr}/index.json");
        let entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            kind: "visualizer".to_string(),
            file: "slow.zip".to_string(),
            ..Default::default()
        };

        // Pre-cancelled flag: index fetch fails with the marker and caches nothing.
        let cancelled = AtomicBool::new(true);
        let error = fetch_index_cancellable(&index_url, &plugins, Some(&cancelled)).unwrap_err();
        assert_eq!(error, CANCELLED_ERROR);
        assert!(is_cancelled_error(&error));
        assert!(load_cached_index(&plugins, &index_url).is_err());

        // Cancel the index fetch mid-transfer.
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_url = index_url.clone();
        let worker_dir = plugins.clone();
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
            load_cached_index(&plugins, &index_url).is_err(),
            "a cancelled fetch is not cached"
        );

        // Cancel a package download mid-transfer: nothing is unpacked.
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_entry = entry.clone();
        let handle = thread::spawn(move || {
            fetch_plugin_package_cancellable(
                &base_url,
                &worker_entry,
                &[],
                &[],
                Some(&worker_cancel),
            )
        });
        thread::sleep(Duration::from_millis(260));
        cancel.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let error = handle.join().expect("worker").unwrap_err();
        assert_eq!(error, CANCELLED_ERROR);
        assert!(is_cancelled_error(&error));
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = fs::remove_dir_all(root);
    }

    fn vec_delegation(publisher: &str, pubkey: &str, signature: &str) -> serde_json::Value {
        serde_json::json!({
            "publisher": publisher,
            "pubkey": pubkey,
            "signature": signature,
        })
    }

    fn vec_entry(publisher: &str, signature: &str) -> RemotePluginEntry {
        RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.0.0".to_string(),
            kind: "visualizer".to_string(),
            file: "plugins/pulse-lines.zip".to_string(),
            sha256: sha256_hex(b"test"),
            signature: signature.to_string(),
            publisher: publisher.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn publisher_delegations_parse_validate_and_roundtrip_cache() {
        use super::{PublisherDelegation, parse_index};
        let index = serde_json::json!({
            "version": 1,
            "delegations": [
                vec_delegation(" acme ", VEC_ACME_A, VEC_DELEGATION_ACME_A),
                vec_delegation("beta", VEC_BETA_B, VEC_DELEGATION_BETA_B),
            ],
            "plugins": [
                { "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "plugins/pulse-lines.zip", "publisher": " acme " },
                { "id": "plain-one", "version": "1.0.0", "kind": "action", "file": "plugins/plain-one.zip" }
            ]
        })
        .to_string();
        let parsed = parse_index(&index).expect("delegations parse");
        assert_eq!(parsed.delegations.len(), 2);
        assert_eq!(
            parsed.delegations[0],
            PublisherDelegation {
                publisher: "acme".to_string(),
                pubkey: VEC_ACME_A.to_string(),
                signature: VEC_DELEGATION_ACME_A.to_string(),
            }
        );
        assert_eq!(parsed.delegations[1].publisher, "beta");
        assert_eq!(parsed.plugins[0].publisher, "acme");
        assert!(parsed.plugins[1].publisher.is_empty());

        // Old indexes stay valid: delegations default to empty.
        let old = parse_index(r#"{"version":1,"plugins":[]}"#).expect("old index");
        assert!(old.delegations.is_empty());
        let old = parse_index(
            r#"{"version":1,"plugins":[{"id":"pulse-lines","version":"1.0.0","kind":"action","file":"a.zip"}]}"#,
        )
        .expect("old entry");
        assert!(old.plugins[0].publisher.is_empty());

        // Invalid delegation shapes fail closed at parse time.
        let parse_with = |delegations: serde_json::Value, publisher: &str| {
            let body = serde_json::json!({
                "version": 1,
                "delegations": delegations,
                "plugins": [{ "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "p.zip", "publisher": publisher }]
            })
            .to_string();
            parse_index(&body)
        };
        let valid = || {
            vec![
                vec_delegation("acme", VEC_ACME_A, VEC_DELEGATION_ACME_A),
                vec_delegation("beta", VEC_BETA_B, VEC_DELEGATION_BETA_B),
            ]
        };
        let acme = vec_delegation("acme", VEC_ACME_A, VEC_DELEGATION_ACME_A);
        let cases: Vec<(serde_json::Value, &str, &str)> = vec![
            (
                serde_json::json!([vec_delegation("Acme", VEC_ACME_A, VEC_DELEGATION_ACME_A)]),
                "acme",
                "publisher가 올바르지",
            ),
            (
                serde_json::json!([vec_delegation("../x", VEC_ACME_A, VEC_DELEGATION_ACME_A)]),
                "acme",
                "publisher가 올바르지",
            ),
            (
                serde_json::json!([vec_delegation(
                    "acme",
                    "not-base64!!",
                    VEC_DELEGATION_ACME_A
                )]),
                "acme",
                "위임 공개 키",
            ),
            (
                serde_json::json!([vec_delegation(
                    "acme",
                    &base64::engine::general_purpose::STANDARD.encode(b"hello"),
                    VEC_DELEGATION_ACME_A
                )]),
                "acme",
                "공개 키 파싱 실패",
            ),
            (
                serde_json::json!([vec_delegation("acme", VEC_ACME_A, "")]),
                "acme",
                "signature가 없습니다",
            ),
            (
                serde_json::json!([vec_delegation("acme", VEC_ACME_A, "not-base64!!")]),
                "acme",
                "위임 signature",
            ),
            (
                serde_json::json!([vec_delegation(
                    "acme",
                    VEC_ACME_A,
                    &base64::engine::general_purpose::STANDARD.encode(b"hello")
                )]),
                "acme",
                "minisign 서명이 아닙니다",
            ),
            (
                serde_json::json!([acme.clone(), acme.clone()]),
                "acme",
                "중복된 키",
            ),
            (
                serde_json::json!(valid()),
                "Bad Pub",
                "publisher가 올바르지",
            ),
            (
                serde_json::json!(valid()),
                "gamma",
                "delegations에 없습니다",
            ),
        ];
        for (delegations, publisher, needle) in cases {
            let error = parse_with(delegations.clone(), publisher).unwrap_err();
            assert!(
                error.contains(needle),
                "delegations={delegations} publisher={publisher}: {error}"
            );
        }
        // Too many delegations are rejected before anything else.
        let too_many: Vec<_> = (0..=super::MAX_DELEGATIONS)
            .map(|index| vec_delegation(&format!("pub-{index}"), VEC_ACME_A, VEC_DELEGATION_ACME_A))
            .collect();
        let error = parse_with(serde_json::json!(too_many), "").unwrap_err();
        assert!(error.contains("너무 많습니다"), "{error}");

        // The cached index round-trips the normalized delegations.
        let root = temp_dir("delegations-cache");
        let plugins = root.join("plugins");
        save_cached_index(&plugins, "http://x/index.json", &parsed, 42).expect("save cache");
        let (loaded, fetched_at) =
            load_cached_index(&plugins, "http://x/index.json").expect("load cache");
        assert_eq!(loaded, parsed);
        assert_eq!(fetched_at, 42);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publisher_delegations_scope_verify_and_fail_closed() {
        use super::{
            PluginTrust, PublisherDelegation, delegation_message, format_key_id, public_key_id,
            trust_for_publisher, verify_plugin_package_with_delegations,
        };
        let root = PluginTrust::single(VEC_ROOT);
        let delegations = vec![
            PublisherDelegation {
                publisher: "acme".to_string(),
                pubkey: VEC_ACME_A.to_string(),
                signature: VEC_DELEGATION_ACME_A.to_string(),
            },
            PublisherDelegation {
                publisher: "beta".to_string(),
                pubkey: VEC_BETA_B.to_string(),
                signature: VEC_DELEGATION_BETA_B.to_string(),
            },
            PublisherDelegation {
                publisher: "acme".to_string(),
                pubkey: VEC_ACME_C.to_string(),
                signature: VEC_DELEGATION_ACME_C.to_string(),
            },
        ];
        assert_eq!(
            delegation_message("acme", VEC_ACME_A),
            format!("momsory-plugin-publisher-v1:acme:{VEC_ACME_A}").into_bytes()
        );

        // Effective trust: root key + only this publisher's delegated keys.
        let acme_trust = trust_for_publisher("acme", &delegations, &root).expect("acme trust");
        assert_eq!(acme_trust.keys, vec![VEC_ROOT, VEC_ACME_A, VEC_ACME_C]);
        assert!(acme_trust.revoked.is_empty());
        let beta_trust = trust_for_publisher("beta", &delegations, &root).expect("beta trust");
        assert_eq!(beta_trust.keys, vec![VEC_ROOT, VEC_BETA_B]);
        assert_eq!(trust_for_publisher("", &delegations, &root).unwrap(), root);
        let error = trust_for_publisher("gamma", &delegations, &root).unwrap_err();
        assert!(error.contains("위임이 인덱스에 없습니다"), "{error}");

        // Publisher packages verify with their delegated key under strict mode.
        let acme_a = vec_entry("acme", VEC_PKG_ACME_A);
        assert_eq!(
            verify_plugin_package_with_delegations(
                &acme_a,
                b"test",
                &root,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        // Second delegated key (rotation within the publisher) also verifies.
        let acme_c = vec_entry("acme", VEC_PKG_ACME_C);
        assert_eq!(
            verify_plugin_package_with_delegations(
                &acme_c,
                b"test",
                &root,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        let beta_b = vec_entry("beta", VEC_PKG_BETA_B);
        assert_eq!(
            verify_plugin_package_with_delegations(
                &beta_b,
                b"test",
                &root,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        // A root key can still sign for any publisher.
        let acme_root = vec_entry("acme", VEC_PKG_ROOT);
        assert_eq!(
            verify_plugin_package_with_delegations(
                &acme_root,
                b"test",
                &root,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        // Isolation: beta's key never verifies acme's package and vice versa.
        let acme_b = vec_entry("acme", VEC_PKG_BETA_B);
        let error = verify_plugin_package_with_delegations(
            &acme_b,
            b"test",
            &root,
            &delegations,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("일치하는 신뢰 키가 없습니다"), "{error}");
        assert!(error.contains("신뢰 키 3개"), "{error}");
        let beta_a = vec_entry("beta", VEC_PKG_ACME_A);
        let error = verify_plugin_package_with_delegations(
            &beta_a,
            b"test",
            &root,
            &delegations,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("일치하는 신뢰 키가 없습니다"), "{error}");
        assert!(error.contains("신뢰 키 2개"), "{error}");
        // A key without a delegation (outsider) never verifies, even if the
        // index entry names a publisher.
        let acme_outsider = vec_entry("acme", VEC_PKG_OUTSIDER);
        let error = verify_plugin_package_with_delegations(
            &acme_outsider,
            b"test",
            &root,
            &delegations,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("일치하는 신뢰 키가 없습니다"), "{error}");
        // Entries without a publisher keep using root keys only.
        let plain_root = vec_entry("", VEC_PKG_ROOT);
        assert_eq!(
            verify_plugin_package_with_delegations(
                &plain_root,
                b"test",
                &root,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        let plain_outsider = vec_entry("", VEC_PKG_OUTSIDER);
        let error = verify_plugin_package_with_delegations(
            &plain_outsider,
            b"test",
            &root,
            &delegations,
            false,
            false,
        )
        .unwrap_err();
        assert!(error.contains("일치하는 신뢰 키가 없습니다"), "{error}");

        // Tampered delegations fail closed: swapping the publisher (beta's
        // delegation re-labeled as acme) or the key breaks the root signature.
        let mut tampered_publisher = delegations.clone();
        tampered_publisher[1].publisher = "acme".to_string();
        let error = trust_for_publisher("acme", &tampered_publisher, &root).unwrap_err();
        assert!(error.contains("위임 서명 검증 실패"), "{error}");
        let mut tampered_key = delegations.clone();
        tampered_key[0].pubkey = VEC_ACME_C.to_string();
        let error = trust_for_publisher("acme", &tampered_key, &root).unwrap_err();
        assert!(error.contains("위임 서명 검증 실패"), "{error}");
        // A delegation signed by a non-root key, or appended alongside valid
        // ones, rejects the publisher (fail closed), even for unsigned entries.
        let outsider_delegation = PublisherDelegation {
            publisher: "acme".to_string(),
            pubkey: VEC_BETA_B.to_string(),
            signature: VEC_DELEGATION_ACME_B_BY_OUTSIDER.to_string(),
        };
        let error = trust_for_publisher("acme", &[outsider_delegation.clone()], &root).unwrap_err();
        assert!(
            error.contains("일치하는 루트 신뢰 키가 없습니다"),
            "{error}"
        );
        let mut mixed = delegations.clone();
        mixed.push(outsider_delegation);
        let error = trust_for_publisher("acme", &mixed, &root).unwrap_err();
        assert!(
            error.contains("일치하는 루트 신뢰 키가 없습니다"),
            "{error}"
        );
        let unsigned = vec_entry("acme", "");
        let error =
            verify_plugin_package_with_delegations(&unsigned, b"test", &root, &mixed, false, false)
                .unwrap_err();
        assert!(error.contains("위임 서명 검증 실패"), "{error}");
        // Entries whose publisher has no delegation at all are rejected.
        let error = trust_for_publisher("gamma", &[], &root).unwrap_err();
        assert!(error.contains("위임이 인덱스에 없습니다"), "{error}");

        // Revoked delegated key: excluded from trust; a package signed by it
        // is reported as revoked, while the publisher's other key still works.
        let acme_c_id = public_key_id(VEC_ACME_C).expect("acme c id");
        let revoked_trust = PluginTrust {
            keys: vec![VEC_ROOT.to_string()],
            revoked: vec![acme_c_id],
        };
        let trust = trust_for_publisher("acme", &delegations, &revoked_trust).expect("trust");
        assert_eq!(trust.keys, vec![VEC_ROOT, VEC_ACME_A]);
        assert_eq!(trust.revoked, vec![acme_c_id]);
        let error = verify_plugin_package_with_delegations(
            &acme_c,
            b"test",
            &revoked_trust,
            &delegations,
            false,
            false,
        )
        .unwrap_err();
        assert!(
            error.contains("폐기되었습니다") && error.contains(&format_key_id(&acme_c_id)),
            "{error}"
        );
        assert_eq!(
            verify_plugin_package_with_delegations(
                &acme_a,
                b"test",
                &revoked_trust,
                &delegations,
                true,
                true
            ),
            Ok(true)
        );
        // Revoked root signer: delegation itself is rejected with its key id.
        let root_id = public_key_id(VEC_ROOT).expect("root id");
        let revoked_root = PluginTrust {
            keys: vec![VEC_ROOT.to_string()],
            revoked: vec![root_id],
        };
        let error = trust_for_publisher("acme", &delegations, &revoked_root).unwrap_err();
        assert!(
            error.contains("위임 서명 키")
                && error.contains("폐기되었습니다")
                && error.contains(&format_key_id(&root_id)),
            "{error}"
        );
        // Wrong root key: delegation signer matches no trusted root key.
        let other_root = PluginTrust::single(VEC_OUTSIDER);
        let error = trust_for_publisher("acme", &delegations, &other_root).unwrap_err();
        assert!(
            error.contains("일치하는 루트 신뢰 키가 없습니다"),
            "{error}"
        );
    }

    #[test]
    fn index_revoked_plugins_validate_and_dedupe() {
        let parsed = parse_index(
            r#"{
                "version": 1,
                "plugins": [{ "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "p.zip" }],
                "revoked": [" Withdrawn-Plugin ", "withdrawn-plugin", "old-plugin"]
            }"#,
        )
        .expect("revoked plugin index");
        assert_eq!(parsed.revoked, ["withdrawn-plugin", "old-plugin"]);
        assert_eq!(parsed.plugins.len(), 1);
        // Older indexes without `revoked` stay valid.
        let plain = parse_index(r#"{"plugins":[]}"#).expect("plain index");
        assert!(plain.revoked.is_empty());
        for (bad, needle) in [
            (r#"{"revoked":["Bad_ID"]}"#, "id"),
            (r#"{"revoked":["example-rings"]}"#, "내장"),
            (r#"{"revoked":["theme-studio"]}"#, "내장"),
            (r#"{"revoked":"pulse-lines"}"#, "JSON"),
        ] {
            let error = parse_index(bad).expect_err(bad);
            assert!(error.contains(needle), "{bad}: {error}");
        }
        let too_many: Vec<String> = (0..=MAX_REVOKED_PLUGINS)
            .map(|index| format!("\"plugin-{index:03}\""))
            .collect();
        let error = parse_index(&format!(r#"{{"revoked":[{}]}}"#, too_many.join(",")))
            .expect_err("too many revoked plugins");
        assert!(
            error.contains("revoked") && error.contains("너무 많습니다"),
            "{error}"
        );
        // A revoked id may still be listed in `plugins`; the UI hides/filters
        // it, and the parsed lists stay independent for that decision.
        let both = parse_index(
            r#"{
                "plugins": [{ "id": "pulse-lines", "version": "1.0.0", "kind": "visualizer", "file": "p.zip" }],
                "revoked": ["pulse-lines"]
            }"#,
        )
        .expect("entry plus revoked");
        assert_eq!(both.revoked, ["pulse-lines"]);
        assert_eq!(both.plugins[0].id, "pulse-lines");
    }

    #[test]
    fn installed_plugin_meta_roundtrip_and_update_state() {
        let root = temp_dir("installed-meta");
        let plugins_dir = root.join("plugins");
        assert!(load_installed(&plugins_dir).is_empty());
        assert!(!installed_meta_path(&plugins_dir).exists());

        let sha_v1 = "a".repeat(64);
        let map = record_installed(&plugins_dir, "pulse-lines", "v1.0.0", &sha_v1)
            .expect("record install");
        assert_eq!(map["pulse-lines"].version, "1.0.0");
        assert_eq!(map["pulse-lines"].sha256, sha_v1);
        assert!(installed_meta_path(&plugins_dir).is_file());
        let sha_v2 = "b".repeat(64);
        let map = record_installed(&plugins_dir, "night-bars", "2.0.0", &sha_v2.to_uppercase())
            .expect("record second");
        assert_eq!(map.len(), 2);
        assert_eq!(map["night-bars"].sha256, sha_v2);
        let loaded = load_installed(&plugins_dir);
        assert_eq!(loaded, map);

        // Corrupt metadata is ignored (advisory only).
        fs::write(installed_meta_path(&plugins_dir), b"{ not json").unwrap();
        assert!(load_installed(&plugins_dir).is_empty());
        // Re-record after corruption and forget one plugin.
        record_installed(&plugins_dir, "pulse-lines", "1.0.0", &sha_v1).unwrap();
        record_installed(&plugins_dir, "night-bars", "2.0.0", &sha_v2).unwrap();
        let map = forget_installed(&plugins_dir, "pulse-lines").expect("forget");
        assert_eq!(map.len(), 1);
        assert!(!load_installed(&plugins_dir).contains_key("pulse-lines"));
        // Forgetting a missing id leaves the file and map untouched.
        let before = fs::read(installed_meta_path(&plugins_dir)).unwrap();
        let map = forget_installed(&plugins_dir, "missing-plugin").expect("forget missing");
        assert_eq!(map.len(), 1);
        assert_eq!(fs::read(installed_meta_path(&plugins_dir)).unwrap(), before);

        // Pruning keeps only ids that still exist locally; an unchanged map
        // leaves the file bytes alone.
        let keep_one: std::collections::BTreeSet<String> =
            ["night-bars"].iter().map(|id| id.to_string()).collect();
        let bytes_before = fs::read(installed_meta_path(&plugins_dir)).unwrap();
        let (map, removed) = prune_installed(&plugins_dir, &keep_one).expect("prune keep");
        assert_eq!(removed, 0);
        assert_eq!(map.len(), 1);
        assert_eq!(
            fs::read(installed_meta_path(&plugins_dir)).unwrap(),
            bytes_before
        );
        let (map, removed) =
            prune_installed(&plugins_dir, &std::collections::BTreeSet::new()).expect("prune all");
        assert_eq!(removed, 1);
        assert!(map.is_empty());
        assert!(load_installed(&plugins_dir).is_empty());

        let entry = RemotePluginEntry {
            id: "pulse-lines".to_string(),
            version: "1.2.0".to_string(),
            sha256: sha_v2.clone(),
            ..RemotePluginEntry::default()
        };
        let meta = InstalledPluginMeta {
            version: "1.0.0".to_string(),
            sha256: sha_v1.clone(),
        };
        assert_eq!(
            plugin_install_state(&entry, None, None),
            PluginInstallState::NotInstalled
        );
        // Newer index version → update (with or without recorded metadata).
        assert_eq!(
            plugin_install_state(&entry, Some("1.0.0"), Some(&meta)),
            PluginInstallState::UpdateAvailable
        );
        assert_eq!(
            plugin_install_state(&entry, Some("1.0.0"), None),
            PluginInstallState::UpdateAvailable
        );
        // Newer local version than the index → no downgrade offered.
        let newer_local_meta = InstalledPluginMeta {
            version: "1.10.0".to_string(),
            sha256: sha_v2.clone(),
        };
        assert_eq!(
            plugin_install_state(&entry, Some("1.10.0"), Some(&newer_local_meta)),
            PluginInstallState::Installed
        );
        // Same version and same ZIP hash → installed.
        let same_meta = InstalledPluginMeta {
            version: "1.2.0".to_string(),
            sha256: sha_v2.clone(),
        };
        assert_eq!(
            plugin_install_state(&entry, Some("1.2.0"), Some(&same_meta)),
            PluginInstallState::Installed
        );
        // Same version but a different ZIP hash → update (republished ZIP).
        let changed_meta = InstalledPluginMeta {
            version: "1.2.0".to_string(),
            sha256: sha_v1.clone(),
        };
        assert_eq!(
            plugin_install_state(&entry, Some("1.2.0"), Some(&changed_meta)),
            PluginInstallState::UpdateAvailable
        );
        // No recorded metadata or no index hash: same version counts as
        // installed because the hashes cannot be compared.
        assert_eq!(
            plugin_install_state(&entry, Some("1.2.0"), None),
            PluginInstallState::Installed
        );
        let no_hash = RemotePluginEntry {
            sha256: String::new(),
            ..entry.clone()
        };
        assert_eq!(
            plugin_install_state(&no_hash, Some("1.2.0"), Some(&changed_meta)),
            PluginInstallState::Installed
        );
        let _ = fs::remove_dir_all(root);
    }
}
