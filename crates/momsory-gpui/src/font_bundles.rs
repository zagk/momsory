//! Bundled theme fonts.
//!
//! A user theme `<id>` may ship font files in `<themes>/<id>/fonts/`
//! (`*.ttf`, `*.otf`, `*.woff2` / `*.woff`, sorted by name, at most
//! [`MAX_BUNDLE_FONTS`] files, [`MAX_BUNDLE_FONT_BYTES`] each and
//! [`MAX_BUNDLE_TOTAL_BYTES`] in total; hidden entries, sub-folders, symlinks
//! and other extensions are ignored). The same folder works for
//! `<themes>/<id>.json` and for `<themes>/<id>/theme.json` bundles. WOFF2 and
//! WOFF files are converted to SFNT (TTF/OTF) bytes before registration
//! (decoded size capped at [`MAX_DECODED_FONT_BYTES`]) so the file stored in
//! the bundle keeps its original compressed form (and remote `sha256` hashes
//! apply to the downloaded file). Bundled fonts are registered with GPUI's
//! text system (`add_fonts`) so a theme's `fonts.ui` / `fonts.mono` stack can
//! name families that are not installed system-wide; the first family of a
//! stack that resolves (installed or bundled) becomes the primary font.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::palette::is_kebab_id;

/// Maximum number of font files in one theme bundle.
pub const MAX_BUNDLE_FONTS: usize = 8;
/// Maximum size of one bundled font file.
pub const MAX_BUNDLE_FONT_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum combined size of all bundled font files of one theme.
pub const MAX_BUNDLE_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum size of one font after WOFF/WOFF2 decompression (32 MiB).
pub const MAX_DECODED_FONT_BYTES: usize = 32 * 1024 * 1024;
/// File extensions accepted inside a bundle `fonts/` folder.
pub const BUNDLE_FONT_EXTENSIONS: &[&str] = &["ttf", "otf", "woff2", "woff"];

/// One font file read from a theme bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleFont {
    /// File name inside the `fonts/` folder (for example `Inter-Regular.ttf`).
    pub name: String,
    pub path: PathBuf,
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch (0 when unknown).
    pub modified_nanos: u128,
    pub bytes: Vec<u8>,
}

impl BundleFont {
    /// Identity used by [`FontBundleRegistry`]: the same path, size and
    /// modification time is treated as the same already-registered font.
    pub fn registry_key(&self) -> (PathBuf, u64, u128) {
        (self.path.clone(), self.len, self.modified_nanos)
    }
}

/// `<themes_dir>/<theme_id>/fonts`.
pub fn bundle_fonts_dir(themes_dir: &Path, theme_id: &str) -> PathBuf {
    themes_dir.join(theme_id).join("fonts")
}

/// Whether `name` is a font file that may live in a bundle `fonts/` folder:
/// a plain `*.ttf` / `*.otf` / `*.woff2` / `*.woff` file name (no leading
/// dot, no path separators).
pub fn is_bundle_font_file(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            BUNDLE_FONT_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

/// Converts bundled font bytes into SFNT (TTF/OTF) bytes ready for the text
/// system. `*.ttf` / `*.otf` data is returned unchanged; WOFF2 (`wOF2`) and
/// WOFF (`wOFF`) files are detected by their magic and decoded (WOFF1 tables
/// are rebuilt into an SFNT with a recomputed `head.checkSumAdjustment`).
/// Decompressed fonts are capped at [`MAX_DECODED_FONT_BYTES`]; TTC/OTC
/// collections are rejected because DirectWrite registration only receives
/// single-font files here.
pub fn font_bytes_for_text_system(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.starts_with(b"wOF2") {
        decode_woff2(&bytes)
    } else if bytes.starts_with(b"wOFF") {
        decode_woff(&bytes)
    } else if bytes.starts_with(b"ttcf") {
        Err("TTC/OTC 컬렉션 폰트는 지원하지 않습니다".to_string())
    } else {
        Ok(bytes)
    }
}

fn decode_woff2(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let limits = woff2_rs::Limits {
        input: MAX_DECODED_FONT_BYTES,
        decoded: MAX_DECODED_FONT_BYTES,
        intermediate: MAX_DECODED_FONT_BYTES,
        ..woff2_rs::Limits::default()
    };
    let decoded = woff2_rs::decode_with_limits(bytes, &limits).map_err(|error| {
        use woff2_rs::Error;
        match error {
            Error::UnsupportedFormat => "지원하지 않는 WOFF2 형식입니다".to_string(),
            Error::InvalidData => "WOFF2 데이터가 손상되었습니다".to_string(),
            Error::LimitExceeded => {
                format!("WOFF2 글꼴이 너무 큽니다 (최대 {MAX_DECODED_FONT_BYTES}바이트)")
            }
            other => format!("WOFF2 변환 실패: {other}"),
        }
    })?;
    if decoded.is_empty() {
        return Err("WOFF2 변환 결과가 비어 있습니다".to_string());
    }
    if decoded.starts_with(b"ttcf") {
        return Err("TTC/OTC 컬렉션 폰트는 지원하지 않습니다".to_string());
    }
    Ok(decoded)
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Result<u16, String> {
    bytes
        .get(offset..offset + 2)
        .map(|raw| u16::from_be_bytes([raw[0], raw[1]]))
        .ok_or_else(|| "WOFF 데이터가 잘렸습니다".to_string())
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32, String> {
    bytes
        .get(offset..offset + 4)
        .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
        .ok_or_else(|| "WOFF 데이터가 잘렸습니다".to_string())
}

fn align4(value: usize) -> usize {
    (value + 3) & !3
}

/// OpenType table checksum: big-endian u32 sum of the table padded with zero
/// bytes to a 4-byte boundary (wrapping).
fn table_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut chunks = data.chunks_exact(4);
    for chunk in &mut chunks {
        sum = sum.wrapping_add(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut tail = [0u8; 4];
        tail[..rest.len()].copy_from_slice(rest);
        sum = sum.wrapping_add(u32::from_be_bytes(tail));
    }
    sum
}

/// Rebuilds an SFNT (TTF/OTF) from a WOFF 1.0 file: zlib-compressed tables
/// are inflated (a `compLength == origLength` table is stored raw), tables
/// are sorted by tag, and the sfnt header, table records, padding and
/// `head.checkSumAdjustment` are regenerated. Metadata/private blocks are
/// ignored.
fn decode_woff(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 44 || !bytes.starts_with(b"wOFF") {
        return Err("WOFF 데이터가 잘렸습니다".to_string());
    }
    let flavor = read_u32_be(bytes, 4)?;
    let length = read_u32_be(bytes, 8)? as usize;
    let num_tables = read_u16_be(bytes, 12)? as usize;
    let reserved = read_u16_be(bytes, 14)?;
    let total_sfnt_size = read_u32_be(bytes, 16)? as usize;
    if length != bytes.len() {
        return Err(format!(
            "WOFF 길이 필드가 실제 크기와 다릅니다 ({length} != {})",
            bytes.len()
        ));
    }
    if reserved != 0 {
        return Err("WOFF 예약 필드가 0이 아닙니다".to_string());
    }
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return Err("TTC/OTC 컬렉션 폰트는 지원하지 않습니다".to_string());
    }
    if num_tables == 0 || num_tables > 512 {
        return Err(format!("WOFF 테이블 수가 올바르지 않습니다: {num_tables}"));
    }
    if total_sfnt_size > MAX_DECODED_FONT_BYTES {
        return Err(format!(
            "WOFF 글꼴이 너무 큽니다 ({total_sfnt_size}바이트 > 최대 {MAX_DECODED_FONT_BYTES}바이트)"
        ));
    }
    let directory_end = 44 + num_tables * 20;
    if bytes.len() < directory_end {
        return Err("WOFF 테이블 디렉터리가 잘렸습니다".to_string());
    }
    struct WoffTable {
        tag: u32,
        data: Vec<u8>,
    }
    let mut tables = Vec::with_capacity(num_tables);
    for index in 0..num_tables {
        let entry = 44 + index * 20;
        let tag = read_u32_be(bytes, entry)?;
        let offset = read_u32_be(bytes, entry + 4)? as usize;
        let comp_length = read_u32_be(bytes, entry + 8)? as usize;
        let orig_length = read_u32_be(bytes, entry + 12)? as usize;
        if comp_length > orig_length {
            return Err(format!(
                "WOFF 테이블 {index}의 압축 크기가 원본 크기보다 큽니다"
            ));
        }
        if orig_length > MAX_DECODED_FONT_BYTES {
            return Err(format!(
                "WOFF 테이블이 너무 큽니다 ({orig_length}바이트 > 최대 {MAX_DECODED_FONT_BYTES}바이트)"
            ));
        }
        let end = offset
            .checked_add(comp_length)
            .ok_or_else(|| "WOFF 테이블 오프셋이 너무 큽니다".to_string())?;
        if end > bytes.len() {
            return Err(format!(
                "WOFF 테이블 {index}이(가) 파일 범위를 벗어났습니다"
            ));
        }
        let raw = &bytes[offset..end];
        let data = if comp_length < orig_length {
            let mut decoded = Vec::with_capacity(orig_length);
            let mut decoder = flate2::read::ZlibDecoder::new(raw).take(orig_length as u64 + 1);
            decoder
                .read_to_end(&mut decoded)
                .map_err(|error| format!("WOFF 테이블 {index} 압축 해제 실패: {error}"))?;
            if decoded.len() != orig_length {
                return Err(format!(
                    "WOFF 테이블 {index} 압축 해제 크기가 다릅니다 ({} != {orig_length})",
                    decoded.len()
                ));
            }
            decoded
        } else {
            raw.to_vec()
        };
        tables.push(WoffTable { tag, data });
    }
    tables.sort_by_key(|table| table.tag);
    if tables.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        return Err("WOFF 테이블 태그가 중복됩니다".to_string());
    }
    // The head table's checkSumAdjustment is recomputed after assembly, so
    // zero it before checksums are taken.
    let head_index = tables
        .iter()
        .position(|table| table.tag == u32::from_be_bytes(*b"head"));
    if let Some(index) = head_index {
        if tables[index].data.len() >= 12 {
            tables[index].data[8..12].fill(0);
        }
    }
    let header_len = 12 + tables.len() * 16;
    let mut offsets = Vec::with_capacity(tables.len());
    let mut cursor = header_len;
    for table in &tables {
        offsets.push(cursor);
        cursor = align4(cursor + table.data.len());
    }
    let total_len = cursor;
    if total_len > MAX_DECODED_FONT_BYTES {
        return Err(format!(
            "WOFF 글꼴이 너무 큽니다 ({total_len}바이트 > 최대 {MAX_DECODED_FONT_BYTES}바이트)"
        ));
    }
    let num_tables = tables.len() as u16;
    let entry_selector = num_tables.ilog2() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = num_tables * 16 - search_range;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&num_tables.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());
    for (table, &offset) in tables.iter().zip(&offsets) {
        out.extend_from_slice(&table.tag.to_be_bytes());
        out.extend_from_slice(&table_checksum(&table.data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(table.data.len() as u32).to_be_bytes());
    }
    for (table, &offset) in tables.iter().zip(&offsets) {
        debug_assert_eq!(out.len(), offset);
        out.extend_from_slice(&table.data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    if let Some(index) = head_index {
        if tables[index].data.len() >= 12 {
            let adjustment = 0xB1B0_AFBAu32.wrapping_sub(table_checksum(&out));
            let start = offsets[index] + 8;
            out[start..start + 4].copy_from_slice(&adjustment.to_be_bytes());
        }
    }
    if out.is_empty() {
        return Err("WOFF 변환 결과가 비어 있습니다".to_string());
    }
    Ok(out)
}

/// Reads the bundled fonts of `theme_id` from `<themes_dir>/<theme_id>/fonts/`.
/// A missing folder (or a missing theme folder) yields `Ok(vec![])`; broken
/// bundles (too many fonts, a file over the size cap, unreadable files) yield
/// an error naming the problem.
pub fn collect_bundle_fonts(themes_dir: &Path, theme_id: &str) -> Result<Vec<BundleFont>, String> {
    if !is_kebab_id(theme_id) {
        return Err(format!("테마 id가 올바르지 않습니다: '{theme_id}'"));
    }
    let dir = bundle_fonts_dir(themes_dir, theme_id);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("번들 폰트 폴더를 읽을 수 없습니다: {error}")),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_bundle_font_file(name))
        .collect();
    names.sort();
    if names.len() > MAX_BUNDLE_FONTS {
        return Err(format!(
            "번들 폰트가 너무 많습니다 ({}개 > 최대 {MAX_BUNDLE_FONTS}개)",
            names.len()
        ));
    }
    let mut fonts = Vec::with_capacity(names.len());
    let mut total: u64 = 0;
    for name in names {
        let path = dir.join(&name);
        // `symlink_metadata` keeps symlinks out: only regular files are read.
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("번들 폰트 {name}: {error}"))?;
        if !metadata.is_file() || metadata.len() == 0 {
            continue;
        }
        let len = metadata.len();
        if len > MAX_BUNDLE_FONT_BYTES {
            return Err(format!(
                "번들 폰트 {name}이(가) 너무 큽니다 ({len}바이트 > 최대 {MAX_BUNDLE_FONT_BYTES}바이트)"
            ));
        }
        total = total.saturating_add(len);
        if total > MAX_BUNDLE_TOTAL_BYTES {
            return Err(format!(
                "번들 폰트 전체 크기가 너무 큽니다 ({total}바이트 > 최대 {MAX_BUNDLE_TOTAL_BYTES}바이트)"
            ));
        }
        let bytes = fs::read(&path)
            .map_err(|error| format!("번들 폰트 {name}을(를) 읽을 수 없습니다: {error}"))?;
        let modified_nanos = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        fonts.push(BundleFont {
            name,
            path,
            len,
            modified_nanos,
            bytes,
        });
    }
    Ok(fonts)
}

/// Remembers which bundle files were already handed to the text system so a
/// theme reload does not register the same bytes again.
#[derive(Default)]
pub struct FontBundleRegistry {
    registered: HashSet<(PathBuf, u64, u128)>,
}

impl FontBundleRegistry {
    pub fn is_registered(&self, font: &BundleFont) -> bool {
        self.registered.contains(&font.registry_key())
    }

    pub fn mark_registered(&mut self, font: &BundleFont) {
        self.registered.insert(font.registry_key());
    }

    /// Number of bundle files handed to the text system so far.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.registered.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.registered.is_empty()
    }
}

/// Registers the bundled fonts of `theme_ids` through `add_fonts`, one file
/// at a time so a corrupt font only skips that file (later fonts still load).
/// Returns `(newly_registered, bundled_font_count_per_theme, warnings)`; the
/// per-theme count includes fonts registered on an earlier pass so cards can
/// keep showing `번들 폰트 N개`.
pub fn register_bundled_fonts(
    themes_dir: &Path,
    theme_ids: &[&str],
    registry: &mut FontBundleRegistry,
    mut add_fonts: impl FnMut(Vec<u8>) -> Result<(), String>,
) -> (usize, BTreeMap<String, usize>, Vec<String>) {
    let mut added = 0usize;
    let mut counts = BTreeMap::new();
    let mut warnings = Vec::new();
    for id in theme_ids {
        match collect_bundle_fonts(themes_dir, id) {
            Ok(fonts) => {
                let mut registered = 0usize;
                for mut font in fonts {
                    if !registry.is_registered(&font) {
                        let raw = std::mem::take(&mut font.bytes);
                        let bytes = match font_bytes_for_text_system(raw) {
                            Ok(bytes) => bytes,
                            Err(error) => {
                                warnings.push(format!(
                                    "테마 '{id}' 번들 폰트 {} 등록 실패: {error}",
                                    font.name
                                ));
                                continue;
                            }
                        };
                        match add_fonts(bytes) {
                            Ok(()) => {
                                registry.mark_registered(&font);
                                added += 1;
                            }
                            Err(error) => {
                                warnings.push(format!(
                                    "테마 '{id}' 번들 폰트 {} 등록 실패: {error}",
                                    font.name
                                ));
                                continue;
                            }
                        }
                    }
                    registered += 1;
                }
                if registered > 0 {
                    counts.insert(id.to_string(), registered);
                }
            }
            Err(error) => warnings.push(format!("테마 '{id}': {error}")),
        }
    }
    (added, counts, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "momsory-font-bundles-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("demo-theme").join("fonts")).unwrap();
        dir
    }

    const ABEL_TTF: &[u8] = include_bytes!("../tests/fixtures/fonts/Abel-Regular.ttf");
    const ABEL_WOFF2: &[u8] = include_bytes!("../tests/fixtures/fonts/Abel.google.woff2");

    fn family_name(data: &[u8]) -> String {
        let face = ttf_parser::Face::parse(data, 0).expect("font parses");
        face.names()
            .into_iter()
            .filter(|name| name.name_id == ttf_parser::name_id::FAMILY)
            .filter_map(|name| name.to_string())
            .next()
            .unwrap_or_default()
    }

    /// Minimal WOFF 1.0 encoder for tests: zlib-compressed tables (raw when
    /// compression does not shrink them) and a 4-byte aligned data section.
    fn encode_woff_for_test(ttf: &[u8]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;
        struct Entry {
            tag: u32,
            checksum: u32,
            orig: Vec<u8>,
            block: Vec<u8>,
            offset: u32,
        }
        let flavor = u32::from_be_bytes(ttf[0..4].try_into().unwrap());
        let num_tables = u16::from_be_bytes(ttf[4..6].try_into().unwrap()) as usize;
        let mut entries = Vec::with_capacity(num_tables);
        for index in 0..num_tables {
            let record = 12 + index * 16;
            let tag = u32::from_be_bytes(ttf[record..record + 4].try_into().unwrap());
            let checksum = u32::from_be_bytes(ttf[record + 4..record + 8].try_into().unwrap());
            let offset =
                u32::from_be_bytes(ttf[record + 8..record + 12].try_into().unwrap()) as usize;
            let length =
                u32::from_be_bytes(ttf[record + 12..record + 16].try_into().unwrap()) as usize;
            let orig = ttf[offset..offset + length].to_vec();
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&orig).unwrap();
            let compressed = encoder.finish().unwrap();
            let block = if compressed.len() < orig.len() {
                compressed
            } else {
                orig.clone()
            };
            entries.push(Entry {
                tag,
                checksum,
                orig,
                block,
                offset: 0,
            });
        }
        let mut cursor = 44 + entries.len() * 20;
        for entry in &mut entries {
            entry.offset = cursor as u32;
            cursor = align4(cursor + entry.block.len());
        }
        let mut woff = Vec::with_capacity(cursor);
        woff.extend_from_slice(b"wOFF");
        woff.extend_from_slice(&flavor.to_be_bytes());
        woff.extend_from_slice(&(cursor as u32).to_be_bytes());
        woff.extend_from_slice(&(entries.len() as u16).to_be_bytes());
        woff.extend_from_slice(&0u16.to_be_bytes());
        woff.extend_from_slice(&(ttf.len() as u32).to_be_bytes());
        woff.extend_from_slice(&1u16.to_be_bytes());
        woff.extend_from_slice(&0u16.to_be_bytes());
        woff.extend_from_slice(&[0u8; 20]); // meta + private blocks
        assert_eq!(woff.len(), 44);
        for entry in &entries {
            woff.extend_from_slice(&entry.tag.to_be_bytes());
            woff.extend_from_slice(&entry.offset.to_be_bytes());
            woff.extend_from_slice(&(entry.block.len() as u32).to_be_bytes());
            woff.extend_from_slice(&(entry.orig.len() as u32).to_be_bytes());
            woff.extend_from_slice(&entry.checksum.to_be_bytes());
        }
        for entry in &entries {
            assert_eq!(woff.len(), entry.offset as usize);
            woff.extend_from_slice(&entry.block);
            while woff.len() % 4 != 0 {
                woff.push(0);
            }
        }
        woff
    }

    #[test]
    fn bundle_font_names_allow_supported_font_files() {
        assert!(is_bundle_font_file("Inter-Regular.ttf"));
        assert!(is_bundle_font_file("JetBrainsMono.OTF"));
        assert!(is_bundle_font_file("My Font 2.otf"));
        assert!(is_bundle_font_file("Inter.woff2"));
        assert!(is_bundle_font_file("Inter.WOFF2"));
        assert!(is_bundle_font_file("Legacy.woff"));
        assert!(!is_bundle_font_file(""));
        assert!(!is_bundle_font_file(".hidden.ttf"));
        assert!(!is_bundle_font_file("notes.txt"));
        assert!(!is_bundle_font_file("font.eot"));
        assert!(!is_bundle_font_file("font.ttc"));
        assert!(!is_bundle_font_file("font.woff3"));
        assert!(!is_bundle_font_file("font.ttf.part"));
        assert!(!is_bundle_font_file("sub/font.ttf"));
        assert!(!is_bundle_font_file("sub\\font.ttf"));
        assert!(!is_bundle_font_file("C:font.ttf"));
        assert!(!is_bundle_font_file("bad\n.ttf"));
    }

    #[test]
    fn woff2_fixture_decodes_to_a_registerable_sfnt() {
        let decoded = font_bytes_for_text_system(ABEL_WOFF2.to_vec()).expect("woff2 decodes");
        assert_eq!(&decoded[..4], &[0x00, 0x01, 0x00, 0x00]);
        assert_eq!(family_name(&decoded), "Abel");
        let original = ttf_parser::Face::parse(ABEL_TTF, 0).unwrap();
        let restored = ttf_parser::Face::parse(&decoded, 0).unwrap();
        assert_eq!(restored.number_of_glyphs(), original.number_of_glyphs());
        assert_eq!(restored.units_per_em(), original.units_per_em());
        assert_eq!(restored.glyph_index('A'), original.glyph_index('A'));

        // TTF/OTF data passes through untouched.
        assert_eq!(
            font_bytes_for_text_system(ABEL_TTF.to_vec()).unwrap(),
            ABEL_TTF
        );

        // Corrupt / truncated WOFF2 and TTC collections are rejected with
        // readable messages.
        let error = font_bytes_for_text_system(b"wOF2-not-a-font".to_vec()).unwrap_err();
        assert!(error.contains("WOFF2"), "{error}");
        let truncated = ABEL_WOFF2[..ABEL_WOFF2.len() / 2].to_vec();
        let error = font_bytes_for_text_system(truncated).unwrap_err();
        assert!(error.contains("WOFF2"), "{error}");
        let error = font_bytes_for_text_system(b"ttcf-collection".to_vec()).unwrap_err();
        assert!(error.contains("TTC/OTC"), "{error}");
    }

    #[test]
    fn woff1_is_rebuilt_into_a_valid_sfnt() {
        let woff = encode_woff_for_test(ABEL_TTF);
        assert!(woff.starts_with(b"wOFF"));
        let decoded = font_bytes_for_text_system(woff.clone()).expect("woff decodes");
        assert_eq!(family_name(&decoded), "Abel");
        let original = ttf_parser::Face::parse(ABEL_TTF, 0).unwrap();
        let restored = ttf_parser::Face::parse(&decoded, 0).unwrap();
        assert_eq!(restored.number_of_glyphs(), original.number_of_glyphs());
        assert_eq!(restored.units_per_em(), original.units_per_em());
        assert_eq!(restored.glyph_index('A'), original.glyph_index('A'));
        // Rebuilt sfnt: 4-byte aligned with a valid whole-font checksum.
        assert_eq!(decoded.len() % 4, 0);
        assert_eq!(table_checksum(&decoded), 0xB1B0_AFBA);
        assert_eq!(decoded, ABEL_TTF, "canonical sfnt matches the source TTF");

        // Malformed WOFF files are rejected.
        let mut bad_length = woff.clone();
        bad_length[8..12].copy_from_slice(&((woff.len() - 4) as u32).to_be_bytes());
        let error = font_bytes_for_text_system(bad_length).unwrap_err();
        assert!(error.contains("길이"), "{error}");

        let mut bad_reserved = woff.clone();
        bad_reserved[14] = 1;
        let error = font_bytes_for_text_system(bad_reserved).unwrap_err();
        assert!(error.contains("예약"), "{error}");

        assert!(font_bytes_for_text_system(woff[..40].to_vec()).is_err());

        let mut bad_compressed = woff.clone();
        bad_compressed[44 + 8..44 + 12].copy_from_slice(
            &(u32::from_be_bytes(ABEL_TTF[0..4].try_into().unwrap())).to_be_bytes(),
        );
        let error = font_bytes_for_text_system(bad_compressed).unwrap_err();
        assert!(error.contains("압축"), "{error}");

        let mut duplicate = woff.clone();
        let first_tag = woff[44..48].to_vec();
        duplicate[64..68].copy_from_slice(&first_tag);
        let error = font_bytes_for_text_system(duplicate).unwrap_err();
        assert!(error.contains("중복"), "{error}");

        let mut collection = woff;
        collection[4..8].copy_from_slice(b"ttcf");
        let error = font_bytes_for_text_system(collection).unwrap_err();
        assert!(error.contains("TTC/OTC"), "{error}");
    }

    #[test]
    fn register_bundled_fonts_decodes_wrappers_and_retries_failures() {
        let dir = fixture("wrappers");
        let fonts = dir.join("demo-theme").join("fonts");
        fs::write(fonts.join("Abel.woff2"), ABEL_WOFF2).unwrap();
        fs::write(fonts.join("Legacy.woff"), encode_woff_for_test(ABEL_TTF)).unwrap();
        fs::write(fonts.join("Broken.woff2"), b"wOF2-not-a-font").unwrap();
        let mut registry = FontBundleRegistry::default();
        let mut calls: Vec<Vec<u8>> = Vec::new();
        let (added, counts, warnings) =
            register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |bytes| {
                calls.push(bytes);
                Ok(())
            });
        // Abel.woff2, Broken.woff2 and Legacy.woff sort by name: the two
        // valid wrappers decode to SFNT before `add_fonts`, the broken one is
        // skipped with a warning naming the file and the decoder error.
        assert_eq!(added, 2);
        assert_eq!(counts.get("demo-theme"), Some(&2));
        assert_eq!(calls.len(), 2);
        assert!(calls[0].starts_with(&[0x00, 0x01, 0x00, 0x00]));
        assert!(calls[1].starts_with(&[0x00, 0x01, 0x00, 0x00]));
        assert!(ttf_parser::Face::parse(&calls[0], 0).is_ok());
        assert!(ttf_parser::Face::parse(&calls[1], 0).is_ok());
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("Broken.woff2") && warnings[0].contains("WOFF2"),
            "{:?}",
            warnings
        );

        // The registered wrappers are not decoded again; the broken one is
        // retried on the next pass.
        calls.clear();
        let (added, counts, warnings) =
            register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |bytes| {
                calls.push(bytes);
                Ok(())
            });
        assert_eq!(added, 0);
        assert!(calls.is_empty());
        assert_eq!(counts.get("demo-theme"), Some(&2));
        assert_eq!(warnings.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_reads_sorted_fonts_and_skips_other_entries() {
        let dir = fixture("collect");
        let fonts = dir.join("demo-theme").join("fonts");
        fs::write(fonts.join("B.OTF"), b"otf-bytes").unwrap();
        fs::write(fonts.join("A.ttf"), b"ttf-bytes").unwrap();
        fs::write(fonts.join("C.woff2"), b"woff2-bytes").unwrap();
        fs::write(fonts.join("D.woff"), b"woff-bytes").unwrap();
        fs::write(fonts.join("notes.txt"), b"not a font").unwrap();
        fs::write(fonts.join(".hidden.ttf"), b"hidden").unwrap();
        fs::write(fonts.join("empty.ttf"), b"").unwrap();
        fs::create_dir(fonts.join("folder.ttf")).unwrap();

        let collected = collect_bundle_fonts(&dir, "demo-theme").expect("collect");
        let names: Vec<&str> = collected.iter().map(|font| font.name.as_str()).collect();
        assert_eq!(names, ["A.ttf", "B.OTF", "C.woff2", "D.woff"]);
        assert_eq!(collected[0].bytes, b"ttf-bytes");
        assert_eq!(collected[0].len, 9);
        assert_eq!(collected[1].bytes, b"otf-bytes");

        // Missing theme folder / fonts folder is not an error.
        assert!(
            collect_bundle_fonts(&dir, "missing-theme")
                .unwrap()
                .is_empty()
        );
        fs::remove_dir_all(fonts).unwrap();
        fs::create_dir(dir.join("demo-theme").join("fonts")).unwrap();
        assert!(collect_bundle_fonts(&dir, "demo-theme").unwrap().is_empty());

        // Invalid theme ids (path traversal attempts) are rejected.
        assert!(collect_bundle_fonts(&dir, "../demo-theme").is_err());
        assert!(collect_bundle_fonts(&dir, "Demo_Theme").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_enforces_count_and_size_limits() {
        let dir = fixture("limits");
        let fonts = dir.join("demo-theme").join("fonts");
        for index in 0..=MAX_BUNDLE_FONTS {
            fs::write(fonts.join(format!("f{index}.ttf")), b"x").unwrap();
        }
        let error = collect_bundle_fonts(&dir, "demo-theme").unwrap_err();
        assert!(error.contains("너무 많습니다"), "{error}");
        for index in 0..=MAX_BUNDLE_FONTS {
            fs::remove_file(fonts.join(format!("f{index}.ttf"))).unwrap();
        }

        // One file over the per-file cap.
        let big = fonts.join("big.ttf");
        let file = fs::File::create(&big).unwrap();
        file.set_len(MAX_BUNDLE_FONT_BYTES + 1).unwrap();
        drop(file);
        let error = collect_bundle_fonts(&dir, "demo-theme").unwrap_err();
        assert!(
            error.contains("big.ttf") && error.contains("너무 큽니다"),
            "{error}"
        );
        fs::remove_file(&big).unwrap();

        // Three files under the per-file cap but over the total cap.
        for index in 0..3 {
            let file = fs::File::create(fonts.join(format!("part{index}.ttf"))).unwrap();
            file.set_len(6 * 1024 * 1024).unwrap();
        }
        let error = collect_bundle_fonts(&dir, "demo-theme").unwrap_err();
        assert!(error.contains("전체 크기"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn registry_registers_each_file_once_and_retries_failures() {
        let dir = fixture("registry");
        let fonts = dir.join("demo-theme").join("fonts");
        fs::write(fonts.join("a.ttf"), b"one").unwrap();
        fs::write(fonts.join("b.otf"), b"two").unwrap();
        let mut registry = FontBundleRegistry::default();
        let mut calls: Vec<Vec<u8>> = Vec::new();
        let (added, counts, warnings) = register_bundled_fonts(
            &dir,
            &["demo-theme", "missing-theme", "../evil"],
            &mut registry,
            |bytes| {
                calls.push(bytes);
                Ok(())
            },
        );
        assert_eq!(added, 2);
        assert_eq!(counts.get("demo-theme"), Some(&2));
        assert!(!counts.contains_key("missing-theme"));
        assert_eq!(calls, vec![b"one".to_vec(), b"two".to_vec()]);
        // The traversal id is reported as a warning, not read.
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("../evil"), "{:?}", warnings);

        // Second pass: nothing is registered again, counts still reported.
        calls.clear();
        let (added, counts, warnings) =
            register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |bytes| {
                calls.push(bytes);
                Ok(())
            });
        assert_eq!(added, 0);
        assert!(calls.is_empty());
        assert_eq!(counts.get("demo-theme"), Some(&2));
        assert!(warnings.is_empty());
        assert_eq!(registry.len(), 2);
        assert!(!registry.is_empty());

        // A changed file (different size/mtime) is registered again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(fonts.join("a.ttf"), b"one-changed").unwrap();
        let (added, _, warnings) =
            register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |_| Ok(()));
        assert_eq!(added, 1);
        assert!(warnings.is_empty());

        // A failing font is reported and retried on the next pass; the other
        // file is still registered.
        fs::remove_dir_all(&dir).unwrap();
        fs::create_dir_all(dir.join("demo-theme").join("fonts")).unwrap();
        fs::write(fonts.join("a.ttf"), b"bad-font").unwrap();
        fs::write(fonts.join("b.ttf"), b"good-font").unwrap();
        let mut registry = FontBundleRegistry::default();
        let (added, counts, warnings) =
            register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |bytes| {
                if bytes == b"bad-font" {
                    Err("DirectWrite error".to_string())
                } else {
                    Ok(())
                }
            });
        assert_eq!(added, 1);
        // Only the font that actually registered is counted for the card badge.
        assert_eq!(counts.get("demo-theme"), Some(&1));
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("a.ttf") && warnings[0].contains("DirectWrite"),
            "{:?}",
            warnings
        );
        let retry = register_bundled_fonts(&dir, &["demo-theme"], &mut registry, |_| Ok(()));
        assert_eq!(retry.0, 1, "the failed font is retried once it can load");
        assert_eq!(retry.1.get("demo-theme"), Some(&2));
        let _ = fs::remove_dir_all(&dir);
    }
}
