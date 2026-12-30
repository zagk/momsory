//! Embeds the Windows version resource and application icon into
//! `momsory-gpui.exe` (FileVersion / ProductVersion follow the workspace
//! package version, so File Explorer, the uninstaller entry and shortcuts show
//! the same version as the release tag).

use std::env;
use std::fs;
use std::path::PathBuf;

/// `0.1.7` → `(0, 1, 7, 0)`; non-numeric suffixes are ignored.
fn version_parts(version: &str) -> (u16, u16, u16, u16) {
    let mut parts = [0u16; 4];
    for (slot, piece) in parts.iter_mut().zip(version.split('.')) {
        let digits: String = piece.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    (parts[0], parts[1], parts[2], parts[3])
}

fn rc_escape_path(path: &str) -> String {
    path.replace('\\', "\\\\").replace('"', "\\\"")
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon = manifest_dir
        .join("..")
        .join("..")
        .join("src-tauri")
        .join("icons")
        .join("icon.ico");
    let icon = icon.canonicalize().unwrap_or(icon);
    let icon_rc = rc_escape_path(&icon.display().to_string());
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (major, minor, patch, build) = version_parts(&version);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("momsory-gpui.rc");
    let rc = format!(
        "1 ICON \"{icon_rc}\"\r\n\
         \r\n\
         1 VERSIONINFO\r\n\
         FILEVERSION {major},{minor},{patch},{build}\r\n\
         PRODUCTVERSION {major},{minor},{patch},{build}\r\n\
         FILEFLAGSMASK 0x3fL\r\n\
         FILEFLAGS 0x0L\r\n\
         FILEOS 0x40004L\r\n\
         FILETYPE 0x1L\r\n\
         FILESUBTYPE 0x0L\r\n\
         BEGIN\r\n\
         \x20   BLOCK \"StringFileInfo\"\r\n\
         \x20   BEGIN\r\n\
         \x20       BLOCK \"040904b0\"\r\n\
         \x20       BEGIN\r\n\
         \x20           VALUE \"CompanyName\", \"momsory\"\r\n\
         \x20           VALUE \"FileDescription\", \"momsory\"\r\n\
         \x20           VALUE \"FileVersion\", \"{version}\"\r\n\
         \x20           VALUE \"InternalName\", \"momsory-gpui\"\r\n\
         \x20           VALUE \"OriginalFilename\", \"momsory-gpui.exe\"\r\n\
         \x20           VALUE \"ProductName\", \"momsory\"\r\n\
         \x20           VALUE \"ProductVersion\", \"{version}\"\r\n\
         \x20       END\r\n\
         \x20   END\r\n\
         \x20   BLOCK \"VarFileInfo\"\r\n\
         \x20   BEGIN\r\n\
         \x20       VALUE \"Translation\", 0x409, 1200\r\n\
         \x20   END\r\n\
         \x20   END\r\n\
         END\r\n"
    );
    fs::write(&rc_path, rc).expect("write momsory-gpui.rc");
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .expect("embed momsory-gpui.exe resources");
}
