//! Persistent RGIDE settings.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
    /// Absolute path to the `rosegold` compiler binary.
    #[serde(default)]
    pub compiler_path: Option<PathBuf>,
    /// User-assigned module colors, keyed by module name (`#rrggbb`).
    #[serde(default)]
    pub module_colors: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub show_explorer: bool,
    #[serde(default = "default_true")]
    pub show_output: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            compiler_path: None,
            module_colors: HashMap::new(),
            show_explorer: true,
            show_output: true,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        Self::load_from(&settings_path())
    }

    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&settings_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn set_module_color(&mut self, name: &str, hex: &str) {
        self.module_colors
            .insert(name.to_string(), crate::mod_blocks::normalize_hex(hex));
    }
}

pub fn settings_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rgide")
        .join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn round_trip_compiler_path() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("rgide-settings-{nanos}.json"));
        let settings = Settings {
            compiler_path: Some(PathBuf::from("/opt/rosegold")),
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded, settings);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn missing_file_is_default() {
        let loaded = Settings::load_from(Path::new("/definitely/missing/rgide-settings.json"));
        assert_eq!(loaded, Settings::default());
        assert!(loaded.show_explorer);
        assert!(loaded.show_output);
    }

    #[test]
    fn round_trip_module_colors_and_panel_flags() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("rgide-settings-colors-{nanos}.json"));
        let mut settings = Settings::default();
        settings.set_module_color("util", "#AaBbCc");
        settings.show_explorer = false;
        settings.save_to(&path).unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(
            loaded.module_colors.get("util").map(String::as_str),
            Some("#aabbcc")
        );
        assert!(!loaded.show_explorer);
        let _ = fs::remove_file(path);
    }
}
