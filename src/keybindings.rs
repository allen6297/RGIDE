//! Command keybindings, overrides, and conflict detection.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandBinding {
    pub id: &'static str,
    pub title: &'static str,
    pub default: &'static str,
}

pub fn commands() -> &'static [CommandBinding] {
    &[
        CommandBinding {
            id: "open-folder",
            title: "Open Folder",
            default: "ctrl-shift-o",
        },
        CommandBinding {
            id: "open-file",
            title: "Open File",
            default: "ctrl-o",
        },
        CommandBinding {
            id: "new-file",
            title: "New File",
            default: "ctrl-n",
        },
        CommandBinding {
            id: "save",
            title: "Save",
            default: "ctrl-s",
        },
        CommandBinding {
            id: "save-all",
            title: "Save All",
            default: "ctrl-shift-s",
        },
        CommandBinding {
            id: "format",
            title: "Format Document",
            default: "shift-alt-f",
        },
        CommandBinding {
            id: "run",
            title: "Run",
            default: "f5",
        },
        CommandBinding {
            id: "debug",
            title: "Debug",
            default: "ctrl-f5",
        },
        CommandBinding {
            id: "stop",
            title: "Stop",
            default: "shift-f5",
        },
        CommandBinding {
            id: "toggle-breakpoint",
            title: "Toggle Breakpoint",
            default: "f9",
        },
        CommandBinding {
            id: "settings",
            title: "Open Settings",
            default: "ctrl-,",
        },
        CommandBinding {
            id: "split-right",
            title: "Split Editor Right",
            default: "ctrl-\\",
        },
        CommandBinding {
            id: "split-down",
            title: "Split Editor Down",
            default: "ctrl-shift-\\",
        },
        CommandBinding {
            id: "quick-open",
            title: "Quick Open",
            default: "ctrl-p",
        },
        CommandBinding {
            id: "search",
            title: "Search in Project",
            default: "ctrl-shift-f",
        },
        CommandBinding {
            id: "problems",
            title: "Show Problems",
            default: "ctrl-shift-m",
        },
        CommandBinding {
            id: "references",
            title: "Find References",
            default: "shift-f12",
        },
        CommandBinding {
            id: "definition",
            title: "Go to Definition",
            default: "f12",
        },
        CommandBinding {
            id: "rename",
            title: "Rename Symbol",
            default: "f2",
        },
        CommandBinding {
            id: "quick-fix",
            title: "Quick Fix",
            default: "ctrl-.",
        },
        CommandBinding {
            id: "toggle-explorer",
            title: "Toggle Explorer",
            default: "ctrl-b",
        },
        CommandBinding {
            id: "toggle-output",
            title: "Toggle Output",
            default: "ctrl-j",
        },
        CommandBinding {
            id: "tests",
            title: "Show Tests",
            default: "ctrl-shift-t",
        },
        CommandBinding {
            id: "repl",
            title: "Open REPL",
            default: "ctrl-shift-y",
        },
        CommandBinding {
            id: "diff",
            title: "Open Diff",
            default: "ctrl-shift-d",
        },
        CommandBinding {
            id: "blame",
            title: "Toggle Inline Blame",
            default: "ctrl-alt-b",
        },
    ]
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeybindingOverrides {
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

impl KeybindingOverrides {
    pub fn chord_for(&self, id: &str) -> String {
        if let Some(chord) = self.bindings.get(id) {
            return chord.clone();
        }
        commands()
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.default.to_string())
            .unwrap_or_default()
    }

    pub fn conflict(&self, id: &str, chord: &str) -> Option<String> {
        let chord = normalize(chord);
        for item in commands() {
            if item.id == id {
                continue;
            }
            if normalize(&self.chord_for(item.id)) == chord {
                return Some(item.title.to_string());
            }
        }
        None
    }

    pub fn set(&mut self, id: &str, chord: &str) {
        let chord = normalize(chord);
        let default = commands()
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.default)
            .unwrap_or("");
        if chord == default {
            self.bindings.remove(id);
        } else {
            self.bindings.insert(id.to_string(), chord);
        }
    }

    pub fn reset(&mut self, id: &str) {
        self.bindings.remove(id);
    }

    pub fn reset_all(&mut self) {
        self.bindings.clear();
    }
}

pub fn normalize(chord: &str) -> String {
    chord.trim().to_ascii_lowercase().replace(' ', "")
}

/// Build a chord from a keystroke. Returns None for modifier-only presses.
pub fn chord_from_key(
    key: &str,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
) -> Option<String> {
    let key = key.to_ascii_lowercase();
    if matches!(
        key.as_str(),
        "control" | "shift" | "alt" | "platform" | "cmd" | "win"
    ) {
        return None;
    }
    let mut parts = Vec::new();
    if control || platform {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    parts.push(match key.as_str() {
        "\\" | "backslash" => "\\",
        other => other,
    });
    Some(parts.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_conflicts_and_resets() {
        let mut keys = KeybindingOverrides::default();
        assert_eq!(keys.chord_for("save"), "ctrl-s");
        assert_eq!(keys.conflict("run", "ctrl-s").as_deref(), Some("Save"));
        keys.set("run", "ctrl-f8");
        assert_eq!(keys.chord_for("run"), "ctrl-f8");
        keys.reset("run");
        assert_eq!(keys.chord_for("run"), "f5");
    }

    #[test]
    fn builds_chords_from_keys() {
        assert_eq!(
            chord_from_key("s", true, false, true, false).as_deref(),
            Some("ctrl-shift-s")
        );
        assert_eq!(chord_from_key("control", true, false, false, false), None);
    }
}
