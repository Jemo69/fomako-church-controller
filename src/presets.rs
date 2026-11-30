//! User-defined image presets, saved to `fomako-presets.json`.
//!
//! A preset stores the whole picture (exposure, colour, enhancement) and,
//! optionally, the camera it belongs to. Nothing here touches pan/tilt; camera
//! position presets stay on the camera itself.
//!
//! Path resolution lives in `config_dir()` only. It follows the same precedence
//! the shared `store::config_dir()` will use (`FOMAKO_CONFIG_DIR`, then the OS
//! config dir, then beside the executable / cwd), so unifying later is a
//! one-line change.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{CameraConfig, ImageSettings};

/// Which camera a preset was saved from. `None` at the `Preset` level means
/// "all cameras".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetCamera {
    pub name: String,
    pub ip: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub camera: Option<PresetCamera>,
    #[serde(default)]
    pub settings: ImageSettings,
}

impl Preset {
    pub fn new(name: String, camera: Option<PresetCamera>, settings: ImageSettings) -> Self {
        Preset {
            name,
            camera,
            settings,
        }
    }

    pub fn camera_label(&self) -> &str {
        match &self.camera {
            Some(cam) => &cam.name,
            None => "All cameras",
        }
    }
}

/// Keep preset path resolution in exactly one place until `src/store.rs` lands.
fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FOMAKO_CONFIG_DIR") {
        let dir = dir.trim();
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("fomako-church-controller");
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("fomako-church-controller");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("fomako-church-controller");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".config")
                .join("fomako-church-controller");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn presets_path() -> PathBuf {
    config_dir().join("fomako-presets.json")
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

/// Read the presets file. A missing file is an empty list; a corrupt file is
/// recovered from the `.bak` copy when possible and otherwise ignored — a bad
/// file never stops the app or blocks the Image page.
pub fn load() -> Vec<Preset> {
    load_from(&presets_path())
}

pub fn load_from(path: &Path) -> Vec<Preset> {
    read_presets(path)
        .or_else(|| read_presets(&backup_path(path)))
        .unwrap_or_default()
}

fn read_presets(path: &Path) -> Option<Vec<Preset>> {
    let data = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<Preset>>(&data).ok()
}

pub fn save(presets: &[Preset]) -> Result<(), String> {
    save_to(&presets_path(), presets)
}

/// Atomic write: a temp file in the same directory, the previous file kept as
/// `.bak`, then a rename so a power cut can never leave half a JSON file.
pub fn save_to(path: &Path, presets: &[Preset]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(presets).map_err(|e| format!("encode: {e}"))?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if path.is_file() {
        let _ = std::fs::copy(path, backup_path(path));
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows cannot rename over an existing file; step the old one aside.
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path).map_err(|second| {
                format!("rename {}: {second} (after {first})", path.display())
            })
        }
    }
}

pub fn applies_to(preset: &Preset, cam: &CameraConfig) -> bool {
    match &preset.camera {
        None => true,
        // IP is the identity. The name is only a fallback for an old file that
        // has no IP, so renaming a camera never re-homes its presets and two
        // cameras called "New Camera" never share them.
        Some(saved) if saved.ip.is_empty() => !saved.name.is_empty() && saved.name == cam.name,
        Some(saved) => saved.ip == cam.ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fomako-presets-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn preset(name: &str, camera: Option<&str>, brightness: u8) -> Preset {
        let mut settings = ImageSettings::default();
        settings.brightness = brightness;
        Preset::new(
            name.to_string(),
            camera.map(|ip| PresetCamera {
                name: format!("Cam {ip}"),
                ip: ip.to_string(),
            }),
            settings,
        )
    }

    #[test]
    fn preset_round_trip_save_reorder_load() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("fomako-presets.json");
        let mut presets = vec![
            preset("Sunday", Some("192.168.5.163"), 7),
            preset("Candlelight", None, 3),
            preset("Bright hall", Some("192.168.5.164"), 11),
        ];
        save_to(&path, &presets).expect("save");
        assert_eq!(load_from(&path), presets);
        // Re-order (down on the first entry), save, load back.
        presets.swap(0, 1);
        save_to(&path, &presets).expect("save reordered");
        assert!(backup_path(&path).exists(), "a later save keeps a .bak");
        let loaded = load_from(&path);
        assert_eq!(loaded, presets);
        assert_eq!(loaded[1].name, "Sunday");
        assert_eq!(loaded[1].settings.brightness, 7);
        assert_eq!(loaded[2].name, "Bright hall");
        assert!(!dir.join("fomako-presets.json.tmp").exists(), "temp file is renamed away");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_presets_file_is_an_empty_list() {
        let dir = temp_dir("missing");
        let path = dir.join("fomako-presets.json");
        assert_eq!(load_from(&path), Vec::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_presets_file_falls_back_to_the_bak_then_empty() {
        let dir = temp_dir("corrupt");
        let path = dir.join("fomako-presets.json");
        let good = vec![preset("Good", None, 5)];
        save_to(&path, &good).expect("first save");
        save_to(&path, &vec![preset("Newer", None, 6)]).expect("second save creates .bak");
        // Corrupt the live file; the .bak still holds the first good list.
        std::fs::write(&path, b"{ not json").expect("corrupt");
        assert_eq!(load_from(&path), good, "recovers from .bak");

        // Corrupt both: the app starts with no presets instead of failing.
        std::fs::write(backup_path(&path), b"[broken").expect("corrupt bak");
        assert_eq!(load_from(&path), Vec::new());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_camera_presets_and_this_camera_presets_are_listed() {
        let cam = CameraConfig {
            name: "Pulpit".into(),
            ip: "192.168.5.163".into(),
            ..CameraConfig::default()
        };
        let all = preset("Everywhere", None, 7);
        let this = preset("Pulpit soft", Some("192.168.5.163"), 8);
        let other = preset("Choir", Some("192.168.5.164"), 9);
        assert!(applies_to(&all, &cam));
        assert!(applies_to(&this, &cam));
        assert!(!applies_to(&other, &cam));
    }
}
