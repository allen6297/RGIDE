//! Breakpoints that persist per file and follow line edits.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BreakpointStore {
    /// Absolute file path to zero-based line numbers.
    #[serde(default)]
    pub files: BTreeMap<String, Vec<usize>>,
    /// Optional conditions, keyed by file then zero-based line.
    #[serde(default)]
    pub conditions: BTreeMap<String, BTreeMap<usize, String>>,
    /// Disabled breakpoints. Missing means enabled.
    #[serde(default)]
    pub disabled: BTreeMap<String, Vec<usize>>,
}

impl BreakpointStore {
    pub fn load() -> Self {
        Self::load_from(&breakpoints_path())
    }

    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&breakpoints_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn lines(&self, file: &Path) -> Vec<usize> {
        self.files.get(&key(file)).cloned().unwrap_or_default()
    }

    pub fn contains(&self, file: &Path, line: usize) -> bool {
        self.lines(file).contains(&line)
    }

    pub fn toggle(&mut self, file: &Path, line: usize) {
        let entry = self.files.entry(key(file)).or_default();
        if let Some(ix) = entry.iter().position(|item| *item == line) {
            entry.remove(ix);
        } else {
            entry.push(line);
            entry.sort_unstable();
        }
        if entry.is_empty() {
            self.files.remove(&key(file));
        }
        if !self.contains(file, line) {
            self.clear_meta(file, line);
        }
    }

    pub fn condition(&self, file: &Path, line: usize) -> Option<String> {
        self.conditions
            .get(&key(file))
            .and_then(|lines| lines.get(&line))
            .cloned()
            .filter(|text| !text.trim().is_empty())
    }

    pub fn set_condition(&mut self, file: &Path, line: usize, condition: &str) {
        if !self.contains(file, line) {
            self.toggle(file, line);
        }
        let trimmed = condition.trim();
        if trimmed.is_empty() {
            if let Some(lines) = self.conditions.get_mut(&key(file)) {
                lines.remove(&line);
                if lines.is_empty() {
                    self.conditions.remove(&key(file));
                }
            }
            return;
        }
        self.conditions
            .entry(key(file))
            .or_default()
            .insert(line, trimmed.to_string());
    }

    pub fn enabled(&self, file: &Path, line: usize) -> bool {
        self.contains(file, line)
            && !self
                .disabled
                .get(&key(file))
                .map(|lines| lines.contains(&line))
                .unwrap_or(false)
    }

    pub fn set_enabled(&mut self, file: &Path, line: usize, enabled: bool) {
        if !self.contains(file, line) {
            return;
        }
        let entry = self.disabled.entry(key(file)).or_default();
        if enabled {
            entry.retain(|item| *item != line);
        } else if !entry.contains(&line) {
            entry.push(line);
            entry.sort_unstable();
        }
        if entry.is_empty() {
            self.disabled.remove(&key(file));
        }
    }

    pub fn remove(&mut self, file: &Path, line: usize) {
        if self.contains(file, line) {
            self.toggle(file, line);
        }
    }

    /// Enabled breakpoints with their conditions, for the debug adapter.
    pub fn enabled_specs(&self) -> Vec<(PathBuf, Vec<(usize, Option<String>)>)> {
        self.files
            .iter()
            .map(|(file, lines)| {
                let path = PathBuf::from(file);
                let specs: Vec<(usize, Option<String>)> = lines
                    .iter()
                    .copied()
                    .filter(|line| self.enabled(&path, *line))
                    .map(|line| (line, self.condition(&path, line)))
                    .collect();
                (path, specs)
            })
            .filter(|(_, specs)| !specs.is_empty())
            .collect()
    }

    fn clear_meta(&mut self, file: &Path, line: usize) {
        if let Some(lines) = self.conditions.get_mut(&key(file)) {
            lines.remove(&line);
            if lines.is_empty() {
                self.conditions.remove(&key(file));
            }
        }
        self.set_enabled(file, line, true);
        if let Some(lines) = self.disabled.get_mut(&key(file)) {
            lines.retain(|item| *item != line);
            if lines.is_empty() {
                self.disabled.remove(&key(file));
            }
        }
    }

    /// Drop every breakpoint in every file.
    pub fn clear_all(&mut self) {
        self.files.clear();
        self.conditions.clear();
        self.disabled.clear();
    }

    /// Forget breakpoints for `path`, or for every file under a deleted folder.
    pub fn remove_path(&mut self, path: &Path) {
        self.files.retain(|file, _| !path_matches(file, path));
        self.conditions.retain(|file, _| !path_matches(file, path));
        self.disabled.retain(|file, _| !path_matches(file, path));
    }

    /// Move breakpoints from `from` to `to`, including files inside a renamed folder.
    pub fn rename_path(&mut self, from: &Path, to: &Path) {
        let moved: Vec<(String, Vec<usize>)> = self
            .files
            .iter()
            .filter(|(file, _)| path_matches(file, from))
            .map(|(file, lines)| (rewrite_key(file, from, to), lines.clone()))
            .collect();
        let moved_conditions: Vec<(String, BTreeMap<usize, String>)> = self
            .conditions
            .iter()
            .filter(|(file, _)| path_matches(file, from))
            .map(|(file, lines)| (rewrite_key(file, from, to), lines.clone()))
            .collect();
        let moved_disabled: Vec<(String, Vec<usize>)> = self
            .disabled
            .iter()
            .filter(|(file, _)| path_matches(file, from))
            .map(|(file, lines)| (rewrite_key(file, from, to), lines.clone()))
            .collect();
        self.remove_path(from);
        for (file, lines) in moved {
            self.files.insert(file, lines);
        }
        for (file, lines) in moved_conditions {
            self.conditions.insert(file, lines);
        }
        for (file, lines) in moved_disabled {
            self.disabled.insert(file, lines);
        }
    }

    /// Move breakpoints after `old` is replaced by `new`.
    pub fn follow_edit(&mut self, file: &Path, old: &str, new: &str) {
        let Some(lines) = self.files.get_mut(&key(file)) else {
            return;
        };
        let previous = lines.clone();
        *lines = shift_lines(lines, old, new);
        let next = lines.clone();
        if next.is_empty() {
            self.files.remove(&key(file));
        }
        self.shift_meta(file, &previous, &next, old, new);
    }

    fn shift_meta(
        &mut self,
        file: &Path,
        previous: &[usize],
        next: &[usize],
        old: &str,
        new: &str,
    ) {
        let remap = |line: usize| -> Option<usize> {
            let shifted = shift_lines(&[line], old, new);
            shifted.first().copied().filter(|line| next.contains(line))
        };
        if let Some(conditions) = self.conditions.remove(&key(file)) {
            let mut moved = BTreeMap::new();
            for (line, condition) in conditions {
                if previous.contains(&line) {
                    if let Some(next_line) = remap(line) {
                        moved.insert(next_line, condition);
                    }
                }
            }
            if !moved.is_empty() {
                self.conditions.insert(key(file), moved);
            }
        }
        if let Some(disabled) = self.disabled.remove(&key(file)) {
            let mut moved = Vec::new();
            for line in disabled {
                if previous.contains(&line) {
                    if let Some(next_line) = remap(line) {
                        moved.push(next_line);
                    }
                }
            }
            moved.sort_unstable();
            moved.dedup();
            if !moved.is_empty() {
                self.disabled.insert(key(file), moved);
            }
        }
    }
}

pub fn breakpoints_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rgide")
        .join("breakpoints.json")
}

fn key(file: &Path) -> String {
    file.to_string_lossy().into_owned()
}

fn path_matches(file: &str, path: &Path) -> bool {
    let path = key(path);
    file == path || file.starts_with(&(path.clone() + "/")) || file.starts_with(&(path + "\\"))
}

fn rewrite_key(file: &str, from: &Path, to: &Path) -> String {
    let from = key(from);
    let to = key(to);
    if file == from {
        to
    } else if let Some(rest) = file.strip_prefix(&(from.clone() + "/")) {
        format!("{to}/{rest}")
    } else if let Some(rest) = file.strip_prefix(&(from + "\\")) {
        format!("{to}\\{rest}")
    } else {
        file.to_string()
    }
}

/// Shift zero-based breakpoint lines when the buffer changes.
pub fn shift_lines(lines: &[usize], old: &str, new: &str) -> Vec<usize> {
    let old_lines: Vec<&str> = old.split('\n').collect();
    let new_lines: Vec<&str> = new.split('\n').collect();
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_changed = old_lines.len().saturating_sub(prefix + suffix);
    let new_changed = new_lines.len().saturating_sub(prefix + suffix);
    let delta = new_changed as isize - old_changed as isize;
    let mut shifted = Vec::new();
    for line in lines {
        if *line < prefix {
            shifted.push(*line);
        } else if *line >= prefix + old_changed {
            let moved = (*line as isize + delta).max(0) as usize;
            shifted.push(moved);
        } else if new_changed > 0 {
            // The breakpoint sat on a replaced line. Keep it on the first new line.
            shifted.push(prefix);
        }
    }
    shifted.sort_unstable();
    shifted.dedup();
    shifted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn toggle_persists_and_follows_inserted_lines() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("rgide-bp-{nanos}.json"));
        let file = PathBuf::from("/tmp/demo.rg");
        let mut store = BreakpointStore::default();
        store.toggle(&file, 2);
        store.save_to(&path).unwrap();
        let loaded = BreakpointStore::load_from(&path);
        assert!(loaded.contains(&file, 2));

        let old = "a\nb\nc\nd\n";
        let new = "a\nb\nNEW\nc\nd\n";
        let mut store = loaded;
        store.follow_edit(&file, old, new);
        assert!(store.contains(&file, 3), "{:?}", store.lines(&file));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn deleting_a_line_moves_later_breakpoints_up() {
        let shifted = shift_lines(&[0, 3], "a\nb\nc\nd\n", "a\nc\nd\n");
        assert_eq!(shifted, vec![0, 2]);
    }

    #[test]
    fn rename_and_delete_keep_breakpoints_with_the_file() {
        let mut store = BreakpointStore::default();
        let file = PathBuf::from("/proj/src/main.rg");
        let other = PathBuf::from("/proj/src/lib.rg");
        store.toggle(&file, 2);
        store.toggle(&other, 1);
        store.rename_path(Path::new("/proj/src"), Path::new("/proj/app"));
        assert!(store.contains(Path::new("/proj/app/main.rg"), 2));
        assert!(store.contains(Path::new("/proj/app/lib.rg"), 1));
        assert!(!store.contains(&file, 2));
        store.remove_path(Path::new("/proj/app/main.rg"));
        assert!(!store.contains(Path::new("/proj/app/main.rg"), 2));
        assert!(store.contains(Path::new("/proj/app/lib.rg"), 1));
        store.clear_all();
        assert!(store.files.is_empty());
    }

    #[test]
    fn conditions_and_disabled_breakpoints_follow_the_file() {
        let mut store = BreakpointStore::default();
        let file = PathBuf::from("/proj/main.rg");
        store.toggle(&file, 4);
        store.set_condition(&file, 4, "count > 1");
        store.set_enabled(&file, 4, false);
        assert_eq!(store.condition(&file, 4).as_deref(), Some("count > 1"));
        assert!(!store.enabled(&file, 4));
        assert!(store.enabled_specs().is_empty());
        store.set_enabled(&file, 4, true);
        assert_eq!(
            store.enabled_specs()[0].1[0].1.as_deref(),
            Some("count > 1")
        );
        store.follow_edit(&file, "a\nb\nc\nd\ne\n", "a\nb\nNEW\nc\nd\ne\n");
        assert_eq!(store.condition(&file, 5).as_deref(), Some("count > 1"));
    }
}
