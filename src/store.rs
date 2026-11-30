//! One resolved, writable config directory for everything the app remembers.
//!
//! Cameras used to live in `./fomako-cameras.json` *and* beside the exe, so a
//! new unzip, a shortcut with another working directory, or an update made the
//! app silently start from defaults. There is now exactly one store:
//!
//! - Windows `%APPDATA%\fomako-church-controller`
//! - macOS `~/Library/Application Support/fomako-church-controller`
//! - Linux `$XDG_CONFIG_HOME/fomako-church-controller` (else `~/.config/...`)
//! - Android the app files dir the JNI layer passes in `FOMAKO_CONFIG_DIR`
//!
//! `FOMAKO_CONFIG_DIR` overrides all of them (USB-portable mode, tests).
//!
//! Writes are atomic (`*.tmp`, fsync, rename) and keep one `.bak` of the last
//! good file. A corrupt config is recovered from the backup, then from an old
//! file next to the exe or in the working directory, and only then defaults —
//! and every one of those steps says which file it used.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;

/// Folder name under the platform config root.
pub const APP_DIR: &str = "fomako-church-controller";
pub const CAMERAS_FILE: &str = "fomako-cameras.json";
pub const FOLLOW_FILE: &str = "fomako-follow.json";

/// Where a loaded value came from. Shown in the log, never guessed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The live file in the config directory.
    Config,
    /// The live file was unreadable; its `.bak` was used.
    Backup,
    /// An old portable copy beside the exe / in the working directory was used.
    Legacy(PathBuf),
    /// Nothing readable anywhere; the caller starts from defaults.
    Defaults,
}

/// Result of a load: a value (or none), where it came from, and a log line.
#[derive(Debug)]
pub struct Loaded<T> {
    pub value: Option<T>,
    /// Where the value came from. Kept for the log and for tests.
    #[allow(dead_code)]
    pub source: Source,
    pub note: String,
}

// ---------------------------------------------------------------- config dir

#[cfg(test)]
thread_local! {
    /// Per-thread override so tests never race each other through the env var.
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The one directory this app writes config into. Created on demand.
pub fn config_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_DIR.with(|cell| cell.borrow().clone()) {
        return dir;
    }
    if let Some(dir) = env_config_dir() {
        return dir;
    }
    platform_config_dir()
}

fn env_config_dir() -> Option<PathBuf> {
    std::env::var_os("FOMAKO_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
}

fn platform_config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(appdata).join(APP_DIR);
        }
        if let Some(home) = home_dir() {
            return home.join("AppData").join("Roaming").join(APP_DIR);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return home
                .join("Library")
                .join("Application Support")
                .join(APP_DIR);
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join(APP_DIR);
        }
        if let Some(home) = home_dir() {
            return home.join(".config").join(APP_DIR);
        }
    }
    #[cfg(target_os = "android")]
    {
        // The APK's files dir is private; the JNI layer sets it at startup.
        if let Some(files) = std::env::var_os("FOMAKO_ANDROID_FILES_DIR")
            .filter(|v| !v.is_empty())
        {
            return PathBuf::from(files);
        }
    }
    // Last resort (and the browser, which persists in localStorage instead).
    std::env::temp_dir().join(APP_DIR)
}

pub fn config_path(file: &str) -> PathBuf {
    config_dir().join(file)
}

/// Old portable locations, most specific first: beside the exe, then cwd.
pub fn legacy_paths(file: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            push_unique(&mut out, dir.join(file));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_unique(&mut out, cwd.join(file));
    }
    out
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !list.contains(&path) {
        list.push(path);
    }
}

// ---------------------------------------------------------------- load

/// Read and parse `file` from the config dir, migrating an old portable copy
/// on first run. Never returns an error: a caller with nothing to load uses
/// its defaults, and `note` says why.
pub fn load_json<T: DeserializeOwned>(file: &str) -> Loaded<T> {
    load_json_from(file, &config_path(file), &legacy_paths(file))
}

fn load_json_from<T: DeserializeOwned>(file: &str, target: &Path, legacy: &[PathBuf]) -> Loaded<T> {
    let mut notes: Vec<String> = Vec::new();

    if is_persistent() && !target.exists() {
        match migrate(target, legacy) {
            Ok(Some(from)) => notes.push(format!(
                "copied the old {} into {}",
                from.display(),
                target.display()
            )),
            Ok(None) => {}
            Err(error) => notes.push(format!(
                "could not copy the old {} into {} ({error})",
                file,
                target.display()
            )),
        }
    }

    match read_parsed(target) {
        Read::Ok(value) => {
            let mut note = format!("{}: loaded {}", file, target.display());
            if !notes.is_empty() {
                note.push_str(&format!("; {}", notes.join("; ")));
            }
            return Loaded {
                value: Some(value),
                source: Source::Config,
                note,
            };
        }
        Read::Missing => {}
        Read::Bad(error) => notes.push(format!("{} is unreadable ({error})", target.display())),
    }

    // A corrupt live file: try the last good backup before anything else.
    let backup = backup_path(target);
    if let Read::Ok(value) = read_parsed(&backup) {
        return Loaded {
            value: Some(value),
            source: Source::Backup,
            note: format!(
                "{}: restored from {} — {}",
                file,
                backup.display(),
                notes.join("; ")
            ),
        };
    }

    // A legacy copy that migration could not copy (read-only config dir).
    for path in legacy {
        if path == target {
            continue;
        }
        if let Read::Ok(value) = read_parsed(path) {
            return Loaded {
                value: Some(value),
                source: Source::Legacy(path.clone()),
                note: format!(
                    "{}: using the old copy at {} — {}",
                    file,
                    path.display(),
                    notes.join("; ")
                ),
            };
        }
    }

    let note = if notes.is_empty() {
        format!(
            "{}: no config in {} — starting from defaults",
            file,
            config_dir().display()
        )
    } else {
        format!(
            "{}: {} — starting from defaults",
            file,
            notes.join("; ")
        )
    };
    Loaded {
        value: None,
        source: Source::Defaults,
        note,
    }
}

enum Read<T> {
    Ok(T),
    Missing,
    Bad(String),
}

fn read_parsed<T: DeserializeOwned>(path: &Path) -> Read<T> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(error) => return Read::Bad(error.to_string()),
    };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(value) => Read::Ok(value),
        Err(error) => Read::Bad(error.to_string()),
    }
}

/// Copy the first readable legacy file into place. Returns the legacy path used.
fn migrate(target: &Path, legacy: &[PathBuf]) -> Result<Option<PathBuf>, String> {
    let Some(from) = legacy.iter().find(|path| path.is_file()) else {
        return Ok(None);
    };
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    // Keep the legacy file: a booth PC may still be booting the old version.
    std::fs::copy(from, target)
        .map_err(|e| format!("{} → {}: {e}", from.display(), target.display()))?;
    Ok(Some(from.clone()))
}

// ---------------------------------------------------------------- save

/// Atomically write `value` to `file` in the config dir, backing up the last
/// good copy first. Every failure is returned so the status line can show it.
pub fn save_json<T: Serialize + DeserializeOwned>(file: &str, value: &T) -> Result<PathBuf, String> {
    let path = config_path(file);
    save_json_to(file, &path, value)?;
    Ok(path)
}

fn save_json_to<T: Serialize + DeserializeOwned>(
    file: &str,
    path: &Path,
    value: &T,
) -> Result<(), String> {
    if !is_persistent() {
        // Browsers keep state in memory/localStorage; there is no file to fail.
        return Ok(());
    }
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no folder", path.display()))?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let text = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("cannot encode {file}: {e}"))?;

    // Keep one .bak of the last *good* file (not of corrupt bytes).
    if path.exists() && matches!(read_parsed::<T>(path), Read::Ok(_)) {
        let backup = backup_path(path);
        write_atomic(&backup, &std::fs::read(path).unwrap_or_default())
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
    }

    write_atomic(path, &text)
}

fn backup_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
}

fn temp_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.tmp", path.display()))
}

/// Write bytes to `path.tmp`, fsync, then rename over `path`. A crash leaves
/// either the old file or the new one, never a half-written config.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(dir) = path.parent() else {
        return Err(format!("{} has no folder", path.display()));
    };
    let tmp = temp_path(path);
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {error}", tmp.display()));
    }
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: cannot replace ({error})", path.display()));
    }
    #[cfg(unix)]
    if let Ok(folder) = std::fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// The browser build has no filesystem; keep every other platform persistent.
fn is_persistent() -> bool {
    !cfg!(target_arch = "wasm32")
}

// ---------------------------------------------------------------- startup line

/// `v0.6.0 | exe: /path/app | config: /home/me/.config/fomako-church-controller`
pub fn startup_line() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    format!(
        "v{} | exe: {} | config: {}",
        env!("CARGO_PKG_VERSION"),
        exe,
        config_dir().display()
    )
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
pub fn with_config_dir<R>(dir: &Path, f: impl FnOnce() -> R) -> R {
    TEST_DIR.with(|cell| {
        let previous = cell.replace(Some(dir.to_path_buf()));
        let result = f();
        cell.replace(previous);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Thing {
        name: String,
        count: u32,
    }

    fn thing(name: &str, count: u32) -> Thing {
        Thing {
            name: name.into(),
            count,
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fomako-store-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn no_config_starts_from_defaults_and_says_so() {
        let dir = scratch("empty");
        let loaded: Loaded<Thing> = with_config_dir(&dir, || load_json("fomako-cameras.json"));
        assert!(loaded.value.is_none());
        assert_eq!(loaded.source, Source::Defaults);
        assert!(loaded.note.contains("defaults"), "{}", loaded.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_file_is_migrated_once_and_kept() {
        let dir = scratch("migrate");
        let config = dir.join("config");
        let portable = dir.join("usb-stick").join("fomako-cameras.json");
        std::fs::create_dir_all(portable.parent().unwrap()).unwrap();
        std::fs::write(
            &portable,
            serde_json::to_vec(&vec![thing("pulpit", 1)]).unwrap(),
        )
        .unwrap();

        let target = config.join("fomako-cameras.json");
        let first: Loaded<Vec<Thing>> =
            load_json_from("fomako-cameras.json", &target, &[portable.clone()]);
        assert_eq!(first.value.unwrap(), vec![thing("pulpit", 1)]);
        assert_eq!(first.source, Source::Config);
        assert!(first.note.contains("copied"), "{}", first.note);
        assert!(target.is_file(), "migrated copy must exist");
        assert!(portable.is_file(), "the legacy file must be kept");

        // A second load reads the config copy; the portable file is now stale.
        std::fs::write(
            &portable,
            serde_json::to_vec(&vec![thing("stale", 9)]).unwrap(),
        )
        .unwrap();
        let second: Loaded<Vec<Thing>> =
            load_json_from("fomako-cameras.json", &target, &[portable.clone()]);
        assert_eq!(second.value.unwrap(), vec![thing("pulpit", 1)]);
        assert_eq!(second.source, Source::Config);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_live_file_falls_back_to_the_backup_then_to_legacy() {
        let dir = scratch("corrupt");
        let target = dir.join("fomako-cameras.json");
        let legacy = dir.join("legacy").join("fomako-cameras.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(
            &legacy,
            serde_json::to_vec(&vec![thing("old", 3)]).unwrap(),
        )
        .unwrap();

        // Save twice so the previous good value lands in the .bak.
        save_json_to("fomako-cameras.json", &target, &vec![thing("v1", 1)]).unwrap();
        save_json_to("fomako-cameras.json", &target, &vec![thing("v2", 2)]).unwrap();
        assert!(backup_path(&target).is_file(), "backup must exist");
        assert!(!temp_path(&target).exists(), "no .tmp left behind");

        std::fs::write(&target, b"{ this is not json").unwrap();
        let from_backup: Loaded<Vec<Thing>> =
            load_json_from("fomako-cameras.json", &target, &[legacy.clone()]);
        assert_eq!(from_backup.value.unwrap(), vec![thing("v1", 1)]);
        assert_eq!(from_backup.source, Source::Backup);
        assert!(from_backup.note.contains("restored"), "{}", from_backup.note);

        // Both live and backup corrupt: the legacy file must win over defaults.
        std::fs::write(backup_path(&target), b"also not json").unwrap();
        let from_legacy: Loaded<Vec<Thing>> =
            load_json_from("fomako-cameras.json", &target, &[legacy.clone()]);
        assert_eq!(from_legacy.value.unwrap(), vec![thing("old", 3)]);
        assert!(matches!(from_legacy.source, Source::Legacy(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_copy_beats_defaults_when_the_config_dir_is_unwritable() {
        let dir = scratch("readonly-legacy");
        // The config folder's parent is a file, so migration cannot copy.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let target = blocker.join("fomako-cameras.json");
        let legacy = dir.join("fomako-cameras.json");
        std::fs::write(
            &legacy,
            serde_json::to_vec(&vec![thing("portable", 4)]).unwrap(),
        )
        .unwrap();

        let loaded: Loaded<Vec<Thing>> =
            load_json_from("fomako-cameras.json", &target, &[legacy.clone()]);
        assert_eq!(
            loaded.value.unwrap(),
            vec![thing("portable", 4)],
            "a legacy config must never be shadowed by defaults"
        );
        assert!(matches!(loaded.source, Source::Legacy(_)));
        assert!(loaded.note.contains("legacy") || loaded.note.contains("old copy"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_override_isolates_the_config_dir() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("env");
        let previous = std::env::var_os("FOMAKO_CONFIG_DIR");
        std::env::set_var("FOMAKO_CONFIG_DIR", &dir);
        let resolved = config_dir();
        std::env::remove_var("FOMAKO_CONFIG_DIR");
        if let Some(previous) = previous {
            std::env::set_var("FOMAKO_CONFIG_DIR", previous);
        }
        assert_eq!(resolved, dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_failure_is_reported_not_swallowed() {
        let dir = scratch("readonly");
        // A parent that is a file, not a folder: create_dir_all must fail.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let target = blocker.join("fomako-cameras.json");
        let error = save_json_to("fomako-cameras.json", &target, &vec![thing("x", 1)])
            .expect_err("a read-only config location must report an error");
        assert!(error.contains("cannot create"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_the_last_good_backup_even_after_a_corrupt_write() {
        let dir = scratch("bak");
        let target = dir.join("fomako-follow.json");
        save_json_to("fomako-follow.json", &target, &thing("good", 1)).unwrap();
        save_json_to("fomako-follow.json", &target, &thing("good", 2)).unwrap();
        let backup = backup_path(&target);
        assert!(backup.is_file(), "overwriting a good file must keep a .bak");
        let backed_up: Thing = match read_parsed(&backup) {
            Read::Ok(value) => value,
            _ => panic!("backup must parse"),
        };
        assert_eq!(backed_up, thing("good", 1));

        // Corrupt the live file, then save again: the good backup stays good.
        std::fs::write(&target, b"garbage").unwrap();
        save_json_to("fomako-follow.json", &target, &thing("good", 3)).unwrap();
        let loaded: Loaded<Thing> = load_json_from("fomako-follow.json", &target, &[]);
        assert_eq!(loaded.value.unwrap(), thing("good", 3));
        let still_good: Thing = match read_parsed(&backup) {
            Read::Ok(value) => value,
            _ => panic!("corrupt bytes must not replace the good backup"),
        };
        assert_eq!(still_good, thing("good", 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
