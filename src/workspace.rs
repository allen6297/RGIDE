//! Open tabs and dirty tracking. UI-independent.

use crate::text::LineEnding;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub path: PathBuf,
    pub saved_text: String,
    pub current_text: String,
    pub line_ending: LineEnding,
}

impl Tab {
    pub fn new(path: PathBuf, text: String) -> Self {
        Self::with_ending(path, text, LineEnding::Lf)
    }

    pub fn with_ending(path: PathBuf, text: String, line_ending: LineEnding) -> Self {
        Self {
            path,
            saved_text: text.clone(),
            current_text: text,
            line_ending,
        }
    }

    pub fn dirty(&self) -> bool {
        self.current_text != self.saved_text
    }

    pub fn title(&self) -> String {
        tab_title(&self.path, self.dirty(), None)
    }

    pub fn mark_saved(&mut self) {
        self.saved_text = self.current_text.clone();
    }
}

#[derive(Debug, Default)]
pub struct Workspace {
    pub root: Option<PathBuf>,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
}

impl Workspace {
    pub fn open_folder(&mut self, root: PathBuf) {
        self.root = Some(root);
    }

    pub fn open_file(&mut self, path: PathBuf, text: String) -> usize {
        self.open_file_with_ending(path, text, LineEnding::Lf)
    }

    pub fn open_file_with_ending(
        &mut self,
        path: PathBuf,
        text: String,
        line_ending: LineEnding,
    ) -> usize {
        if let Some(ix) = self.tabs.iter().position(|tab| same_path(&tab.path, &path)) {
            self.active = Some(ix);
            return ix;
        }
        self.tabs.push(Tab::with_ending(path, text, line_ending));
        let ix = self.tabs.len() - 1;
        self.active = Some(ix);
        ix
    }

    /// Point open tabs at `to` after `from` is renamed. Folder renames move children.
    pub fn rename_path(&mut self, from: &Path, to: &Path) {
        for tab in &mut self.tabs {
            if let Some(next) = rewrite_under(&tab.path, from, to) {
                tab.path = next;
            }
        }
    }

    /// Close tabs for `path`, or for every open file under a deleted folder.
    /// Returns the closed indexes, highest first, so editor state can be removed in order.
    pub fn close_under(&mut self, path: &Path) -> Vec<usize> {
        let mut closed: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| rewrite_under(&tab.path, path, path).is_some())
            .map(|(ix, _)| ix)
            .collect();
        closed.sort_unstable();
        for ix in closed.iter().rev() {
            self.close_tab(*ix);
        }
        closed.reverse();
        closed
    }

    pub fn close_tab(&mut self, ix: usize) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        self.active = match self.active {
            Some(_active) if self.tabs.is_empty() => None,
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            Some(active) if active > ix => Some(active - 1),
            other => other,
        };
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|ix| self.tabs.get(ix))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.active.and_then(|ix| self.tabs.get_mut(ix))
    }

    pub fn set_active_text(&mut self, text: String) {
        if let Some(tab) = self.active_tab_mut() {
            tab.current_text = text;
        }
    }

    pub fn any_dirty(&self) -> bool {
        self.tabs.iter().any(Tab::dirty)
    }

    /// Tab labels. Files that share a name include enough parent folders to tell them apart.
    pub fn tab_titles(&self) -> Vec<String> {
        disambiguate_titles(&self.tabs)
    }
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("untitled")
}

fn tab_title(path: &Path, dirty: bool, label: Option<&str>) -> String {
    let name = label.unwrap_or_else(|| file_name(path));
    if dirty {
        format!("{name}*")
    } else {
        name.to_string()
    }
}

fn path_suffix(path: &Path, parts: usize) -> String {
    let mut names: Vec<&str> = path
        .iter()
        .filter_map(|part| part.to_str())
        .filter(|part| !part.is_empty() && *part != "/" && *part != "\\")
        .collect();
    if names.is_empty() {
        return file_name(path).to_string();
    }
    let start = names.len().saturating_sub(parts.max(1));
    names.drain(..start);
    names.join("/")
}

/// Give each open tab a label. Shared file names grow a parent folder until they differ.
pub fn disambiguate_titles(tabs: &[Tab]) -> Vec<String> {
    let mut parts = vec![1usize; tabs.len()];
    loop {
        let labels: Vec<String> = tabs
            .iter()
            .zip(parts.iter())
            .map(|(tab, count)| path_suffix(&tab.path, *count))
            .collect();
        let mut changed = false;
        for ix in 0..tabs.len() {
            let clash = labels
                .iter()
                .enumerate()
                .any(|(other, label)| other != ix && label == &labels[ix]);
            if clash {
                let depth = tabs[ix]
                    .path
                    .iter()
                    .filter(|part| {
                        part.to_str()
                            .is_some_and(|text| !text.is_empty() && text != "/" && text != "\\")
                    })
                    .count()
                    .max(1);
                if parts[ix] < depth {
                    parts[ix] += 1;
                    changed = true;
                }
            }
        }
        if !changed {
            return tabs
                .iter()
                .zip(labels)
                .map(|(tab, label)| tab_title(&tab.path, tab.dirty(), Some(&label)))
                .collect();
        }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
}

fn rewrite_under(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    if path == from {
        return Some(to.to_path_buf());
    }
    path.strip_prefix(from).ok().map(|rest| to.join(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_same_file_reuses_tab() {
        let mut ws = Workspace::default();
        ws.open_file(PathBuf::from("a.rg"), "one".into());
        ws.open_file(PathBuf::from("b.rg"), "two".into());
        let ix = ws.open_file(PathBuf::from("a.rg"), "ignored".into());
        assert_eq!(ix, 0);
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active, Some(0));
    }

    #[test]
    fn dirty_indicator_and_save() {
        let mut tab = Tab::new(PathBuf::from("main.rg"), "fn main() {}".into());
        assert!(!tab.dirty());
        assert_eq!(tab.title(), "main.rg");
        tab.current_text.push('\n');
        assert!(tab.dirty());
        assert_eq!(tab.title(), "main.rg*");
        tab.mark_saved();
        assert!(!tab.dirty());
    }

    #[test]
    fn freshly_opened_normalized_text_is_clean() {
        let tab = Tab::with_ending(
            PathBuf::from("main.rg"),
            "mod main;\n\nimport util;\n".into(),
            crate::text::LineEnding::Crlf,
        );
        assert!(!tab.dirty());
        assert_eq!(tab.title(), "main.rg");
        assert_eq!(tab.line_ending, crate::text::LineEnding::Crlf);
    }

    #[test]
    fn rename_and_delete_update_open_tabs() {
        let mut ws = Workspace::default();
        ws.open_file(PathBuf::from("/proj/src/main.rg"), "main".into());
        ws.open_file(PathBuf::from("/proj/src/lib.rg"), "lib".into());
        ws.open_file(PathBuf::from("/proj/readme.md"), "hi".into());
        ws.rename_path(Path::new("/proj/src"), Path::new("/proj/app"));
        assert_eq!(ws.tabs[0].path, PathBuf::from("/proj/app/main.rg"));
        assert_eq!(ws.tabs[1].path, PathBuf::from("/proj/app/lib.rg"));
        assert_eq!(ws.tabs[2].path, PathBuf::from("/proj/readme.md"));
        let closed = ws.close_under(Path::new("/proj/app"));
        assert_eq!(closed, vec![1, 0]);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].path, PathBuf::from("/proj/readme.md"));
    }

    #[test]
    fn shared_file_names_include_the_parent_folder() {
        let mut ws = Workspace::default();
        ws.open_file(PathBuf::from("/proj/src/hello/lib.rg"), "hello".into());
        ws.open_file(PathBuf::from("/proj/src/math/add/lib.rg"), "add".into());
        ws.open_file(PathBuf::from("/proj/main.rg"), "main".into());
        ws.tabs[0].current_text.push('\n');
        assert_eq!(ws.tab_titles(), ["hello/lib.rg*", "add/lib.rg", "main.rg"]);
    }

    #[test]
    fn close_tab_adjusts_active() {
        let mut ws = Workspace::default();
        ws.open_file(PathBuf::from("a.rg"), "".into());
        ws.open_file(PathBuf::from("b.rg"), "".into());
        ws.open_file(PathBuf::from("c.rg"), "".into());
        ws.active = Some(1);
        ws.close_tab(1);
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active, Some(1));
        assert_eq!(ws.tabs[1].path, PathBuf::from("c.rg"));
    }
}
