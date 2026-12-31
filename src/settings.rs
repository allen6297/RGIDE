//! Persistent RGIDE settings.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

fn default_explorer_width() -> u32 {
    DEFAULT_EXPLORER_WIDTH
}

fn default_output_height() -> u32 {
    DEFAULT_OUTPUT_HEIGHT
}

pub const DEFAULT_EXPLORER_WIDTH: u32 = 260;
pub const DEFAULT_OUTPUT_HEIGHT: u32 = 220;
pub const MIN_EXPLORER_WIDTH: u32 = 160;
pub const MAX_EXPLORER_WIDTH: u32 = 640;
pub const MIN_OUTPUT_HEIGHT: u32 = 120;
pub const MAX_OUTPUT_HEIGHT: u32 = 640;

pub fn clamp_explorer_width(width: f32) -> u32 {
    width
        .round()
        .clamp(MIN_EXPLORER_WIDTH as f32, MAX_EXPLORER_WIDTH as f32) as u32
}

pub fn clamp_output_height(height: f32) -> u32 {
    height
        .round()
        .clamp(MIN_OUTPUT_HEIGHT as f32, MAX_OUTPUT_HEIGHT as f32) as u32
}

/// Visible size after a hide/show cycle. Hidden panels report 0; showing
/// restores the size the user last chose.
pub fn visible_panel_size(show: bool, stored: u32) -> f32 {
    if show { stored as f32 } else { 0. }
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
    #[serde(default = "default_explorer_width")]
    pub explorer_width: u32,
    #[serde(default = "default_output_height")]
    pub output_height: u32,
    /// Show parameter-name and inferred-type inlay hints.
    #[serde(default = "default_true")]
    pub show_inlay_hints: bool,
    /// Optional debug adapter command. Empty means `<compiler> dap`.
    #[serde(default)]
    pub debug_adapter: Option<String>,
    /// `dark` or `light`.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// `off`, `delay`, or `focus`.
    #[serde(default = "default_autosave")]
    pub autosave: String,
    /// Delay in milliseconds when auto-save is `delay`.
    #[serde(default = "default_autosave_delay")]
    pub autosave_delay_ms: u64,
    /// Show inline blame for the current line.
    #[serde(default)]
    pub inline_blame: bool,
    /// User keybinding overrides, command id to chord.
    #[serde(default)]
    pub keybindings: crate::keybindings::KeybindingOverrides,
}

fn default_theme() -> String {
    "dark".into()
}

fn default_autosave() -> String {
    "off".into()
}

fn default_autosave_delay() -> u64 {
    1000
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            compiler_path: None,
            module_colors: HashMap::new(),
            show_explorer: true,
            show_output: true,
            explorer_width: DEFAULT_EXPLORER_WIDTH,
            output_height: DEFAULT_OUTPUT_HEIGHT,
            show_inlay_hints: true,
            debug_adapter: None,
            theme: default_theme(),
            autosave: default_autosave(),
            autosave_delay_ms: default_autosave_delay(),
            inline_blame: false,
            keybindings: crate::keybindings::KeybindingOverrides::default(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        Self::load_from(&settings_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut settings: Self = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        settings.explorer_width = clamp_explorer_width(settings.explorer_width as f32);
        settings.output_height = clamp_output_height(settings.output_height as f32);
        settings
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

    pub fn clear_module_color(&mut self, name: &str) {
        self.module_colors.remove(name);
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

    #[test]
    fn hide_and_show_restores_the_chosen_panel_size() {
        let chosen_width = clamp_explorer_width(312.4);
        let chosen_height = clamp_output_height(188.0);
        assert_eq!(chosen_width, 312);
        assert_eq!(chosen_height, 188);
        assert_eq!(visible_panel_size(false, chosen_width), 0.);
        assert_eq!(visible_panel_size(true, chosen_width), 312.);
        assert_eq!(visible_panel_size(false, chosen_height), 0.);
        assert_eq!(visible_panel_size(true, chosen_height), 188.);
        assert_eq!(clamp_explorer_width(20.), MIN_EXPLORER_WIDTH);
        assert_eq!(clamp_output_height(900.), MAX_OUTPUT_HEIGHT);
    }

    #[test]
    fn round_trip_panel_sizes() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("rgide-settings-sizes-{nanos}.json"));
        let settings = Settings {
            explorer_width: 340,
            output_height: 180,
            show_explorer: false,
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.explorer_width, 340);
        assert_eq!(loaded.output_height, 180);
        assert!(!loaded.show_explorer);
        let _ = fs::remove_file(path);
    }
}
