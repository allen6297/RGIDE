//! Per-project session: tabs, cursors, panels, and breakpoints.

use crate::breakpoints::BreakpointStore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CursorPos {
    pub line: u32,
    pub character: u32,
    pub scroll_x: f32,
    pub scroll_y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    #[serde(default)]
    pub show_explorer: bool,
    #[serde(default)]
    pub show_output: bool,
    #[serde(default)]
    pub explorer_width: u32,
    #[serde(default)]
    pub output_height: u32,
    #[serde(default)]
    pub activity: String,
    #[serde(default)]
    pub bottom_tab: String,
    #[serde(default)]
    pub cursors: HashMap<String, CursorPos>,
    #[serde(default)]
    pub breakpoints: BreakpointStore,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            show_explorer: true,
            show_output: true,
            explorer_width: 260,
            output_height: 220,
            activity: "explorer".into(),
            bottom_tab: "terminal".into(),
            cursors: HashMap::new(),
            breakpoints: BreakpointStore::default(),
        }
    }
}

impl Session {
    pub fn load(project: &Path) -> Self {
        fs::read_to_string(session_path(project))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> std::io::Result<()> {
        let path = session_path(project);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }
}

pub fn session_path(project: &Path) -> PathBuf {
    project.join(".rgide").join("session.json")
}

pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn session_round_trip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-session-{nanos}"));
        fs::create_dir_all(&root).unwrap();
        let mut session = Session::default();
        session.activity = "source-control".into();
        session.cursors.insert(
            "main.rg".into(),
            CursorPos {
                line: 3,
                character: 2,
                scroll_x: 0.0,
                scroll_y: 40.0,
            },
        );
        session.save(&root).unwrap();
        let loaded = Session::load(&root);
        assert_eq!(loaded.activity, "source-control");
        assert_eq!(loaded.cursors["main.rg"].line, 3);
        let _ = fs::remove_dir_all(root);
    }
}
