//! Windows login autostart for the GPUI prototype.
//!
//! Registers the executable under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! with its own value name (`com.momsory.gpui`) so it never collides with the
//! Tauri app's `com.momsory.desktop` entry. Uses `reg.exe` (no extra crates).

use std::path::Path;

pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "com.momsory.gpui";

/// Command line stored in the Run value (quoted executable path + `--hidden`).
/// The prototype hides to the tray on launch when `closeToTray` is on and
/// shows normally (or stays hidden if the user never enables the tray).
pub fn command_value(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

/// Returns whether the prototype's autostart value is currently registered.
#[cfg(target_os = "windows")]
pub fn is_enabled() -> bool {
    std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", VALUE_NAME])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub fn is_enabled() -> bool {
    false
}

/// Registers or removes the login autostart value and returns the state the OS
/// reports afterwards.
#[cfg(target_os = "windows")]
pub fn set_enabled(enabled: bool, exe: &Path) -> Result<bool, String> {
    if enabled {
        let output = std::process::Command::new("reg")
            .args([
                "add",
                RUN_KEY,
                "/v",
                VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &command_value(exe),
                "/f",
            ])
            .output()
            .map_err(|error| format!("reg.exe 실행 실패: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "자동 시작 등록 실패 (종료 코드 {:?})",
                output.status.code()
            ));
        }
    } else if is_enabled() {
        let output = std::process::Command::new("reg")
            .args(["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
            .output()
            .map_err(|error| format!("reg.exe 실행 실패: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "자동 시작 해제 실패 (종료 코드 {:?})",
                output.status.code()
            ));
        }
    }
    Ok(is_enabled())
}

#[cfg(not(target_os = "windows"))]
pub fn set_enabled(_enabled: bool, _exe: &Path) -> Result<bool, String> {
    Err("자동 시작은 Windows에서만 지원합니다".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_command_value_quotes_the_executable_path() {
        let value = command_value(Path::new(r"C:\Program Files\momsory\momsory-gpui.exe"));
        assert_eq!(
            value,
            "\"C:\\Program Files\\momsory\\momsory-gpui.exe\" --hidden"
        );
        assert!(RUN_KEY.ends_with(r"CurrentVersion\Run"));
        assert_eq!(VALUE_NAME, "com.momsory.gpui");
        assert_ne!(VALUE_NAME, "com.momsory.desktop");
    }
}
