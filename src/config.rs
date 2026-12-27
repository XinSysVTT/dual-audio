use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_SECONDARY_VOLUME_PCT: u32 = 150;
pub const MAX_DELAY_MS: u32 = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// `None` means Follow Windows Default playback device.
    pub primary_device_id: Option<String>,
    /// Friendly-name fallback if Windows reassigns a USB endpoint ID.
    pub primary_device_name: Option<String>,
    pub secondary_device_id: Option<String>,
    pub secondary_device_name: Option<String>,
    /// Secondary volume percentage (`0..=150`).
    pub secondary_volume_pct: u32,
    pub secondary_muted: bool,
    /// Additional delay offset on the secondary device (`0..=500` ms).
    pub delay_ms: u32,
    pub auto_start_mirroring: bool,
    pub minimize_to_tray_on_close: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            primary_device_id: None,
            primary_device_name: None,
            secondary_device_id: None,
            secondary_device_name: None,
            secondary_volume_pct: 100,
            secondary_muted: false,
            delay_ms: 0,
            auto_start_mirroring: false,
            minimize_to_tray_on_close: true,
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        self.secondary_volume_pct = self.secondary_volume_pct.min(MAX_SECONDARY_VOLUME_PCT);
        self.delay_ms = self.delay_ms.min(MAX_DELAY_MS);
        self
    }

    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let clean = self.clone().sanitized();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create config dir: {e}"))?;
            }
        }
        let json = serde_json::to_string_pretty(&clean)
            .map_err(|e| format!("failed to serialize config: {e}"))?;

        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &json).map_err(|e| format!("failed to write temp config: {e}"))?;
        if let Err(rename_err) = fs::rename(&tmp, path) {
            // Windows rename may fail if target is temporarily locked; fall back to direct write.
            let _ = fs::remove_file(&tmp);
            fs::write(path, &json)
                .map_err(|e| format!("failed to save config ({rename_err}; fallback: {e})"))?;
        }
        Ok(())
    }
}

/// Resolves a saved device within `(id, friendly_name)` entries:
/// 1) exact endpoint ID match,
/// 2) case-insensitive friendly-name fallback.
pub fn resolve_device_index(
    devices: &[(String, String)],
    saved_id: Option<&str>,
    saved_name: Option<&str>,
) -> Option<usize> {
    if let Some(id) = saved_id.filter(|s| !s.is_empty()) {
        if let Some(idx) = devices.iter().position(|(dev_id, _)| dev_id == id) {
            return Some(idx);
        }
    }
    if let Some(name) = saved_name.filter(|s| !s.is_empty()) {
        let target = name.to_ascii_lowercase();
        if let Some(idx) = devices
            .iter()
            .position(|(_, dev_name)| dev_name.to_ascii_lowercase() == target)
        {
            return Some(idx);
        }
    }
    None
}

#[cfg(windows)]
pub fn default_config_path() -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) {
            let mut len = 0usize;
            while *pwstr.0.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(pwstr.0, len);
            let dir = PathBuf::from(OsString::from_wide(slice));
            CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
            return dir.join("DualAudio").join("config.json");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("dual-audio-config.json")))
        .unwrap_or_else(|| PathBuf::from("dual-audio-config.json"))
}

#[cfg(not(windows))]
pub fn default_config_path() -> PathBuf {
    PathBuf::from("dual-audio-config.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn config_roundtrip_and_sanitization() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("dual-audio-cfg-test-{unique}"))
            .join("config.json");

        let cfg = AppConfig {
            primary_device_id: Some("id-primary".into()),
            primary_device_name: Some("USB Mic Headphones".into()),
            secondary_device_id: Some("id-secondary".into()),
            secondary_device_name: Some("Logitech G Pro X".into()),
            secondary_volume_pct: 999,
            secondary_muted: true,
            delay_ms: 1200,
            auto_start_mirroring: true,
            minimize_to_tray_on_close: false,
        };
        cfg.save_to_path(&path).unwrap();

        let loaded = AppConfig::load_from_path(&path);
        assert_eq!(loaded.primary_device_id.as_deref(), Some("id-primary"));
        assert_eq!(loaded.secondary_device_name.as_deref(), Some("Logitech G Pro X"));
        assert_eq!(loaded.secondary_volume_pct, MAX_SECONDARY_VOLUME_PCT);
        assert_eq!(loaded.delay_ms, MAX_DELAY_MS);
        assert!(loaded.secondary_muted);
        assert!(loaded.auto_start_mirroring);
        assert!(!loaded.minimize_to_tray_on_close);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn config_missing_or_corrupt_returns_default() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let missing = std::env::temp_dir().join(format!("dual-audio-missing-{unique}.json"));
        assert_eq!(AppConfig::load_from_path(&missing), AppConfig::default());

        let corrupt = std::env::temp_dir().join(format!("dual-audio-corrupt-{unique}.json"));
        fs::write(&corrupt, "{not valid json").unwrap();
        assert_eq!(AppConfig::load_from_path(&corrupt), AppConfig::default());
        let _ = fs::remove_file(&corrupt);
    }

    #[test]
    fn resolve_device_prefers_id_then_case_insensitive_name() {
        let devices = vec![
            ("id-a".to_string(), "Speakers (Realtek)".to_string()),
            ("id-b".to_string(), "Headset (Logitech G)".to_string()),
            ("id-c".to_string(), "Headphones (USB Mic)".to_string()),
        ];

        assert_eq!(
            resolve_device_index(&devices, Some("id-b"), Some("Speakers (Realtek)")),
            Some(1)
        );
        assert_eq!(
            resolve_device_index(&devices, Some("stale-id"), Some("headphones (usb mic)")),
            Some(2)
        );
        assert_eq!(
            resolve_device_index(&devices, Some("missing"), Some("missing")),
            None
        );
        assert_eq!(resolve_device_index(&devices, None, None), None);
    }
}
