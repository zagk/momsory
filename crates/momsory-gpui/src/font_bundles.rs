//! Bundled theme fonts.
//!
//! A user theme `<id>` may ship font files in `<themes>/<id>/fonts/`
//! (`*.ttf` / `*.otf`, sorted by name, at most [`MAX_BUNDLE_FONTS`] files,
//! [`MAX_BUNDLE_FONT_BYTES`] each and [`MAX_BUNDLE_TOTAL_BYTES`] in total;
//! hidden entries, sub-folders, symlinks and other extensions are ignored).
//! The same folder works for `<themes>/<id>.json` and for
//! `<themes>/<id>/theme.json` bundles. Bundled fonts are registered with
//! GPUI's text system (`add_fonts`) so a theme's `fonts.ui` / `fonts.mono`
//! stack can name families that are not installed system-wide; the first
//! family of a stack that resolves (installed or bundled) becomes the
//! primary font.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::palette::is_kebab_id;

/// Maximum number of font files in one theme bundle.
pub const MAX_BUNDLE_FONTS: usize = 8;
/// Maximum size of one bundled font file.
pub const MAX_BUNDLE_FONT_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum combined size of all bundled font files of one theme.
pub const MAX_BUNDLE_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
/// File extensions accepted inside a bundle `fonts/` folder.
pub const BUNDLE_FONT_EXTENSIONS: &[&str] = &["ttf", "otf"];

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
/// a plain `*.ttf` / `*.otf` file name (no leading dot, no path separators).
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
                        let bytes = std::mem::take(&mut font.bytes);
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

    #[test]
    fn bundle_font_names_allow_ttf_and_otf_files_only() {
        assert!(is_bundle_font_file("Inter-Regular.ttf"));
        assert!(is_bundle_font_file("JetBrainsMono.OTF"));
        assert!(is_bundle_font_file("My Font 2.otf"));
        assert!(!is_bundle_font_file(""));
        assert!(!is_bundle_font_file(".hidden.ttf"));
        assert!(!is_bundle_font_file("notes.txt"));
        assert!(!is_bundle_font_file("font.woff2"));
        assert!(!is_bundle_font_file("font.ttf.part"));
        assert!(!is_bundle_font_file("sub/font.ttf"));
        assert!(!is_bundle_font_file("sub\\font.ttf"));
        assert!(!is_bundle_font_file("C:font.ttf"));
        assert!(!is_bundle_font_file("bad\n.ttf"));
    }

    #[test]
    fn collect_reads_sorted_fonts_and_skips_other_entries() {
        let dir = fixture("collect");
        let fonts = dir.join("demo-theme").join("fonts");
        fs::write(fonts.join("B.OTF"), b"otf-bytes").unwrap();
        fs::write(fonts.join("A.ttf"), b"ttf-bytes").unwrap();
        fs::write(fonts.join("notes.txt"), b"not a font").unwrap();
        fs::write(fonts.join(".hidden.ttf"), b"hidden").unwrap();
        fs::write(fonts.join("empty.ttf"), b"").unwrap();
        fs::create_dir(fonts.join("folder.ttf")).unwrap();

        let collected = collect_bundle_fonts(&dir, "demo-theme").expect("collect");
        let names: Vec<&str> = collected.iter().map(|font| font.name.as_str()).collect();
        assert_eq!(names, ["A.ttf", "B.OTF"]);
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
