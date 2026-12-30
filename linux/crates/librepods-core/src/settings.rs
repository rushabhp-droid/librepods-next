use crate::models::DeviceData;
use log::{debug, error, info};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn atomic_write_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub fn atomic_write_file(path: &Path, content: &str) -> io::Result<()> {
    let parent = atomic_write_parent(path);
    std::fs::create_dir_all(parent)?;
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{filename}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

fn resolve_xdg_dir(env_value: Option<&str>, home: &str, fallback_suffix: &str) -> PathBuf {
    if let Some(val) = env_value
        && !val.is_empty()
        && Path::new(val).is_absolute()
    {
        return PathBuf::from(val);
    }
    let base = if home.is_empty() { "." } else { home };
    PathBuf::from(base).join(fallback_suffix)
}

pub fn xdg_config_home() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    resolve_xdg_dir(xdg.as_deref(), &home, ".config")
}

fn xdg_config_dir() -> PathBuf {
    xdg_config_home().join("librepods")
}

fn xdg_data_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    let xdg = std::env::var("XDG_DATA_HOME").ok();
    resolve_xdg_dir(xdg.as_deref(), &home, ".local/share")
}

pub fn get_devices_path() -> PathBuf {
    xdg_data_dir().join("librepods").join("devices.json")
}

pub fn get_preferences_path() -> PathBuf {
    xdg_config_dir().join("preferences.toml")
}

pub fn get_legacy_preferences_path() -> PathBuf {
    xdg_config_dir().join("preferences.json")
}

pub fn get_app_settings_path() -> PathBuf {
    xdg_config_dir().join("app_settings.toml")
}

fn legacy_app_settings_paths() -> [PathBuf; 2] {
    [
        xdg_config_dir().join("app_settings.json"),
        xdg_data_dir().join("app_settings.json"),
    ]
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub tray_text_mode: bool,
    pub stem_control: bool,
}

impl AppSettings {
    pub fn load() -> Self {
        Self::load_with_migration(&get_app_settings_path(), &legacy_app_settings_paths())
    }

    pub fn load_with_migration(toml_path: &Path, legacy_json_paths: &[PathBuf]) -> Self {
        if toml_path.exists() {
            return Self::load_from(toml_path);
        }

        for legacy_path in legacy_json_paths {
            let Ok(raw) = std::fs::read_to_string(legacy_path) else {
                continue;
            };
            match serde_json::from_str::<Self>(&raw) {
                Ok(settings) => {
                    info!(
                        "Migrating legacy settings from {} to {}",
                        legacy_path.display(),
                        toml_path.display()
                    );
                    if settings.try_save_to(toml_path)
                        && let Err(e) = std::fs::remove_file(legacy_path)
                    {
                        debug!(
                            "Could not remove legacy settings file {}: {}",
                            legacy_path.display(),
                            e
                        );
                    }
                    return settings;
                }
                Err(e) => {
                    error!(
                        "Failed to parse legacy settings at {}: {}",
                        legacy_path.display(),
                        e
                    );
                }
            }
        }

        Self::default()
    }

    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_else(|e| {
                error!("Failed to parse settings at {}: {}", path.display(), e);
                Self::default()
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                error!("Failed to read settings at {}: {}", path.display(), e);
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        self.save_to(&get_app_settings_path());
    }

    pub fn save_to(&self, path: &Path) {
        let _ = self.try_save_to(path);
    }

    fn try_save_to(&self, path: &Path) -> bool {
        match toml::to_string_pretty(self) {
            Ok(content) => {
                debug!("Writing settings to {}", path.display());
                if let Err(e) = atomic_write_file(path, &content) {
                    error!("Failed to write settings to {}: {}", path.display(), e);
                    return false;
                }
                true
            }
            Err(e) => {
                error!("Failed to serialize settings: {}", e);
                false
            }
        }
    }
}

pub fn load_preferences_map() -> HashMap<String, HashMap<String, bool>> {
    load_preferences_from(&get_preferences_path(), &get_legacy_preferences_path())
}

pub fn load_preferences_from(
    toml_path: &Path,
    legacy_json_path: &Path,
) -> HashMap<String, HashMap<String, bool>> {
    match std::fs::read_to_string(toml_path) {
        Ok(raw) => toml::from_str(&raw).unwrap_or_else(|e| {
            error!(
                "Failed to parse preferences at {}: {}",
                toml_path.display(),
                e
            );
            HashMap::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::read_to_string(legacy_json_path) {
                Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
                    error!(
                        "Failed to parse legacy preferences at {}: {}",
                        legacy_json_path.display(),
                        e
                    );
                    HashMap::new()
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
                Err(e) => {
                    error!(
                        "Failed to read legacy preferences at {}: {}",
                        legacy_json_path.display(),
                        e
                    );
                    HashMap::new()
                }
            }
        }
        Err(e) => {
            error!(
                "Failed to read preferences at {}: {}",
                toml_path.display(),
                e
            );
            HashMap::new()
        }
    }
}

pub fn load_devices_map() -> HashMap<String, DeviceData> {
    let path = get_devices_path();
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                error!("Failed to read devices file {}: {}", path.display(), e);
            }
            return HashMap::new();
        }
    };
    serde_json::from_str(&raw).unwrap_or_else(|e| {
        error!("Failed to deserialize devices file: {}", e);
        HashMap::new()
    })
}

pub fn save_devices_map(devices: &HashMap<String, DeviceData>) {
    let path = get_devices_path();
    match serde_json::to_string_pretty(devices) {
        Ok(json) => {
            if let Err(e) = atomic_write_file(&path, &json) {
                error!("Failed to write devices file {}: {}", path.display(), e);
            }
        }
        Err(e) => error!("Failed to serialize devices file: {}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_settings_round_trip() {
        let dir = std::env::temp_dir().join(format!("librepods_test_{}", std::process::id()));
        let path = dir.join("app_settings.toml");

        let original = AppSettings {
            tray_text_mode: true,
            stem_control: true,
        };
        original.save_to(&path);

        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded, original);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_settings_defaults_for_missing_fields() {
        let dir = std::env::temp_dir().join(format!("librepods_partial_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app_settings.toml");
        std::fs::write(&path, "tray_text_mode = true\n").unwrap();

        let loaded = AppSettings::load_from(&path);
        assert!(loaded.tray_text_mode);
        assert!(!loaded.stem_control);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_settings_ignores_legacy_theme_field() {
        let dir =
            std::env::temp_dir().join(format!("librepods_legacy_theme_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app_settings.toml");
        std::fs::write(
            &path,
            "theme = \"CatppuccinMocha\"\ntray_text_mode = true\nstem_control = true\n",
        )
        .unwrap();

        let loaded = AppSettings::load_from(&path);
        assert!(loaded.tray_text_mode);
        assert!(loaded.stem_control);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_settings_migrates_legacy_json() {
        let dir =
            std::env::temp_dir().join(format!("librepods_migrate_json_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let toml_path = dir.join("app_settings.toml");
        let legacy_path = dir.join("app_settings.json");
        std::fs::write(
            &legacy_path,
            r#"{"theme": "Dark", "tray_text_mode": true, "stem_control": false}"#,
        )
        .unwrap();

        let loaded =
            AppSettings::load_with_migration(&toml_path, std::slice::from_ref(&legacy_path));
        assert!(loaded.tray_text_mode);
        assert!(!loaded.stem_control);
        assert!(toml_path.exists());
        assert!(!legacy_path.exists());

        let reloaded = AppSettings::load_from(&toml_path);
        assert_eq!(reloaded, loaded);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preferences_loads_toml_and_falls_back_to_json() {
        let dir = std::env::temp_dir().join(format!("librepods_prefs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let toml_path = dir.join("preferences.toml");
        let json_path = dir.join("preferences.json");

        std::fs::write(
            &json_path,
            r#"{"AA:BB:CC:DD:EE:FF": {"autoConnect": false}}"#,
        )
        .unwrap();
        let from_json = load_preferences_from(&toml_path, &json_path);
        assert_eq!(
            from_json
                .get("AA:BB:CC:DD:EE:FF")
                .and_then(|m| m.get("autoConnect")),
            Some(&false)
        );

        std::fs::write(&toml_path, "[\"AA:BB:CC:DD:EE:FF\"]\nautoConnect = true\n").unwrap();
        let from_toml = load_preferences_from(&toml_path, &json_path);
        assert_eq!(
            from_toml
                .get("AA:BB:CC:DD:EE:FF")
                .and_then(|m| m.get("autoConnect")),
            Some(&true)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_parent_handles_bare_filename() {
        assert_eq!(
            atomic_write_parent(Path::new("app_settings.toml")),
            Path::new(".")
        );
        assert_eq!(
            atomic_write_parent(Path::new("/tmp/foo/app_settings.toml")),
            Path::new("/tmp/foo")
        );
    }

    #[test]
    fn resolve_xdg_dir_ignores_empty_and_relative_values() {
        assert_eq!(
            resolve_xdg_dir(Some("/custom/cfg"), "/home/u", ".config"),
            PathBuf::from("/custom/cfg")
        );
        assert_eq!(
            resolve_xdg_dir(Some(""), "/home/u", ".config"),
            PathBuf::from("/home/u/.config")
        );
        assert_eq!(
            resolve_xdg_dir(Some("relative/dir"), "/home/u", ".config"),
            PathBuf::from("/home/u/.config")
        );
        assert_eq!(
            resolve_xdg_dir(None, "", ".local/share"),
            PathBuf::from("./.local/share")
        );
    }
}
