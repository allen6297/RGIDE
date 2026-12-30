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
        let name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("untitled");
        if self.dirty() {
            format!("{name}*")
        } else {
            name.to_string()
        }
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
