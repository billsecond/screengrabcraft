//! Whether Windows keeps the Print Screen key for its own screen capture.
//!
//! Windows 11 opens its own capture on a bare Print Screen unless the owner turns off "Use the
//! Print screen key to open screen capture" (Settings › Accessibility › Keyboard). A program can
//! still register the key as a global shortcut, and is told it has it, but its presses never
//! arrive. The setting is the owner's: it is only read here, never changed.

/// The first Windows 11 build where the key is Windows' own unless the owner says otherwise.
const DEFAULT_ON_BUILD: u32 = 22621;

/// The page of Windows' settings the switch is on.
pub const SETTINGS_URL: &str = "ms-settings:easeofaccess-keyboard";

/// Whether a bare Print Screen opens Windows' own capture rather than reaching a program.
/// Always `false` off Windows.
pub fn kept_by_windows() -> bool {
    imp::kept_by_windows()
}

/// The answer from the owner's setting (absent when never set) and Windows' build number.
pub fn kept(setting: Option<u32>, build: Option<u32>) -> bool {
    match setting {
        Some(v) => v != 0,
        None => build.is_some_and(|b| b >= DEFAULT_ON_BUILD),
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    pub fn kept_by_windows() -> bool {
        let setting = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Control Panel\\Keyboard")
            .ok()
            .and_then(|k| k.get_value::<u32, _>("PrintScreenKeyForSnippingEnabled").ok());
        let build = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
            .ok()
            .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber").ok())
            .and_then(|b| b.trim().parse::<u32>().ok());
        super::kept(setting, build)
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn kept_by_windows() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_setting_decides_and_the_build_when_it_was_never_set() {
        // Set: the setting alone decides, whatever the build.
        assert!(kept(Some(1), Some(19045)));
        assert!(kept(Some(1), None));
        assert!(!kept(Some(0), Some(26300)));
        assert!(!kept(Some(0), None));
        // Never set: Windows 11 from 22H2 keeps the key, earlier builds don't.
        assert!(kept(None, Some(26300)));
        assert!(kept(None, Some(DEFAULT_ON_BUILD)));
        assert!(!kept(None, Some(DEFAULT_ON_BUILD - 1)));
        assert!(!kept(None, Some(19045)));
        // Nothing known: no warning.
        assert!(!kept(None, None));
    }
}
