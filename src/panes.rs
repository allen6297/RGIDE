//! Split editor layout. Paths identify open files; the workspace owns the buffers.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    Right,
    Down,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: u64,
    #[serde(default)]
    pub tabs: Vec<PathBuf>,
    #[serde(default)]
    pub active: Option<PathBuf>,
    /// When the active tab is Markdown or HTML, show the preview instead of the source.
    #[serde(default)]
    pub preview: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Pane(Pane),
    Split {
        id: u64,
        axis: Axis,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub root: Node,
    pub focused: u64,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
}

fn default_next_id() -> u64 {
    2
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            root: Node::Pane(Pane {
                id: 1,
                tabs: Vec::new(),
                active: None,
                preview: false,
            }),
            focused: 1,
            next_id: 2,
        }
    }
}

impl Layout {
    pub fn pane(&self, id: u64) -> Option<&Pane> {
        find_pane(&self.root, id)
    }

    pub fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        find_pane_mut(&mut self.root, id)
    }

    pub fn focused_pane(&self) -> &Pane {
        self.pane(self.focused)
            .or_else(|| first_pane(&self.root))
            .expect("layout always has a pane")
    }

    pub fn focused_pane_mut(&mut self) -> &mut Pane {
        let id = if self.pane(self.focused).is_some() {
            self.focused
        } else {
            first_pane(&self.root).map(|pane| pane.id).unwrap_or(1)
        };
        self.focused = id;
        self.pane_mut(id).expect("layout always has a pane")
    }

    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        collect_panes(&self.root, &mut out);
        out
    }

    pub fn open_in_focused(&mut self, path: PathBuf) {
        let pane = self.focused_pane_mut();
        if !pane.tabs.iter().any(|tab| tab == &path) {
            pane.tabs.push(path.clone());
        }
        pane.active = Some(path);
        pane.preview = false;
    }

    /// Split the focused pane. The new pane starts with the same active file.
    pub fn split_focused(&mut self, axis: Axis) -> u64 {
        let source = self.focused;
        let active = self.pane(source).and_then(|pane| pane.active.clone());
        let new_id = self.alloc();
        let split_id = self.alloc();
        let new_pane = Node::Pane(Pane {
            id: new_id,
            tabs: active.iter().cloned().collect(),
            active,
            preview: false,
        });
        split_node(&mut self.root, source, axis, split_id, new_pane);
        self.focused = new_id;
        new_id
    }

    pub fn focus(&mut self, pane: u64) {
        if self.pane(pane).is_some() {
            self.focused = pane;
        }
    }

    pub fn activate(&mut self, pane: u64, path: &Path) {
        self.focus(pane);
        if let Some(slot) = self.pane_mut(pane)
            && slot.tabs.iter().any(|tab| tab == path)
        {
            slot.active = Some(path.to_path_buf());
        }
    }

    /// Move a tab into `target`. The source pane closes when its last tab leaves.
    pub fn move_tab(&mut self, from: u64, path: &Path, target: u64) {
        if from == target {
            self.activate(target, path);
            return;
        }
        let Some(source) = self.pane_mut(from) else {
            return;
        };
        let Some(ix) = source.tabs.iter().position(|tab| tab == path) else {
            return;
        };
        source.tabs.remove(ix);
        if source.active.as_deref() == Some(path) {
            source.active = source
                .tabs
                .get(ix.saturating_sub(1))
                .cloned()
                .or_else(|| source.tabs.first().cloned());
        }
        let empty = source.tabs.is_empty();
        if let Some(dest) = self.pane_mut(target) {
            if !dest.tabs.iter().any(|tab| tab == path) {
                dest.tabs.push(path.to_path_buf());
            }
            dest.active = Some(path.to_path_buf());
            dest.preview = false;
        }
        self.focused = target;
        if empty {
            self.close_pane(from);
        }
    }

    /// Drop a tab on a pane edge: split that pane and move the tab into the new side.
    pub fn drop_on_edge(&mut self, from: u64, path: &Path, target: u64, axis: Axis, before: bool) {
        self.focus(target);
        let new_id = self.split_focused(axis);
        // split_focused copied the target's active file into the new pane. Replace it.
        if let Some(pane) = self.pane_mut(new_id) {
            pane.tabs.clear();
            pane.active = None;
        }
        if before {
            // Put the new pane on the leading side by swapping children after the split.
            swap_split_children(&mut self.root, target);
        }
        self.move_tab(from, path, new_id);
    }

    pub fn close_tab(&mut self, pane: u64, path: &Path) {
        let Some(slot) = self.pane_mut(pane) else {
            return;
        };
        let Some(ix) = slot.tabs.iter().position(|tab| tab == path) else {
            return;
        };
        slot.tabs.remove(ix);
        if slot.active.as_deref() == Some(path) {
            slot.active = slot
                .tabs
                .get(ix.saturating_sub(1))
                .cloned()
                .or_else(|| slot.tabs.first().cloned());
        }
        if slot.tabs.is_empty() && self.panes().len() > 1 {
            self.close_pane(pane);
        }
    }

    pub fn close_pane(&mut self, id: u64) {
        if matches!(self.root, Node::Pane(_)) {
            if let Node::Pane(pane) = &mut self.root {
                pane.tabs.clear();
                pane.active = None;
                pane.preview = false;
            }
            return;
        }
        if let Some(next) = remove_pane(&mut self.root, id) {
            self.root = next;
        }
        if self.pane(self.focused).is_none() {
            self.focused = first_pane(&self.root).map(|pane| pane.id).unwrap_or(1);
        }
    }

    pub fn set_ratio(&mut self, split: u64, ratio: f32) {
        set_ratio(&mut self.root, split, ratio.clamp(0.15, 0.85));
    }

    pub fn contains_path(&self, path: &Path) -> bool {
        self.panes()
            .iter()
            .any(|pane| pane.tabs.iter().any(|tab| tab == path))
    }

    pub fn retain_existing(&mut self, exists: impl Fn(&Path) -> bool) {
        let ids: Vec<u64> = self.panes().iter().map(|pane| pane.id).collect();
        for id in ids {
            let tabs = self
                .pane(id)
                .map(|pane| pane.tabs.clone())
                .unwrap_or_default();
            for path in tabs {
                if !exists(&path) {
                    self.close_tab(id, &path);
                }
            }
        }
        self.close_empty_panes();
    }

    /// Drop panes that have no tabs when another pane is still open.
    ///
    /// A restored split can keep an empty side after its files were closed or
    /// never copied. One empty pane stays, so the window still has an editor.
    pub fn close_empty_panes(&mut self) {
        if self.panes().len() <= 1 {
            return;
        }
        let any_tabs = self.panes().iter().any(|pane| !pane.tabs.is_empty());
        let keep = if self
            .pane(self.focused)
            .is_some_and(|pane| !any_tabs || !pane.tabs.is_empty())
        {
            self.focused
        } else {
            self.panes()
                .iter()
                .find(|pane| !any_tabs || !pane.tabs.is_empty())
                .map(|pane| pane.id)
                .unwrap_or(self.focused)
        };
        let empty: Vec<u64> = self
            .panes()
            .iter()
            .filter(|pane| pane.tabs.is_empty() && pane.id != keep)
            .map(|pane| pane.id)
            .collect();
        for id in empty {
            if self.panes().len() > 1 {
                self.close_pane(id);
            }
        }
        if self.pane(self.focused).is_none() {
            self.focused = first_pane(&self.root).map(|pane| pane.id).unwrap_or(1);
        }
    }

    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn load(project: &Path) -> Self {
        let path = layout_path(project);
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> std::io::Result<()> {
        let path = layout_path(project);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }
}

pub fn layout_path(project: &Path) -> PathBuf {
    project.join(".rgide").join("layout.json")
}

fn find_pane(node: &Node, id: u64) -> Option<&Pane> {
    match node {
        Node::Pane(pane) if pane.id == id => Some(pane),
        Node::Pane(_) => None,
        Node::Split { first, second, .. } => find_pane(first, id).or_else(|| find_pane(second, id)),
    }
}

fn find_pane_mut(node: &mut Node, id: u64) -> Option<&mut Pane> {
    match node {
        Node::Pane(pane) if pane.id == id => Some(pane),
        Node::Pane(_) => None,
        Node::Split { first, second, .. } => {
            if find_pane(first, id).is_some() {
                find_pane_mut(first, id)
            } else {
                find_pane_mut(second, id)
            }
        }
    }
}

fn first_pane(node: &Node) -> Option<&Pane> {
    match node {
        Node::Pane(pane) => Some(pane),
        Node::Split { first, .. } => first_pane(first),
    }
}

fn collect_panes<'a>(node: &'a Node, out: &mut Vec<&'a Pane>) {
    match node {
        Node::Pane(pane) => out.push(pane),
        Node::Split { first, second, .. } => {
            collect_panes(first, out);
            collect_panes(second, out);
        }
    }
}

fn split_node(node: &mut Node, pane_id: u64, axis: Axis, split_id: u64, new_pane: Node) {
    match node {
        Node::Pane(pane) if pane.id == pane_id => {
            let old = Node::Pane(pane.clone());
            *node = Node::Split {
                id: split_id,
                axis,
                ratio: 0.5,
                first: Box::new(old),
                second: Box::new(new_pane),
            };
        }
        Node::Pane(_) => {}
        Node::Split { first, second, .. } => {
            split_node(first, pane_id, axis, split_id, new_pane.clone());
            split_node(second, pane_id, axis, split_id, new_pane);
        }
    }
}

fn swap_split_children(node: &mut Node, pane_id: u64) {
    match node {
        Node::Pane(_) => {}
        Node::Split { first, second, .. } => {
            let first_has = find_pane(first, pane_id).is_some();
            let second_is_new = matches!(second.as_ref(), Node::Pane(_));
            if first_has && second_is_new {
                std::mem::swap(first, second);
            } else {
                swap_split_children(first, pane_id);
                swap_split_children(second, pane_id);
            }
        }
    }
}

fn remove_pane(node: &mut Node, id: u64) -> Option<Node> {
    match node {
        Node::Pane(pane) if pane.id == id => None,
        Node::Pane(_) => Some(node.clone()),
        Node::Split { first, second, .. } => {
            let left = remove_pane(first, id);
            let right = remove_pane(second, id);
            match (left, right) {
                (Some(left), Some(right)) => Some(Node::Split {
                    id: match node {
                        Node::Split { id, .. } => *id,
                        Node::Pane(_) => 0,
                    },
                    axis: match node {
                        Node::Split { axis, .. } => *axis,
                        Node::Pane(_) => Axis::Right,
                    },
                    ratio: match node {
                        Node::Split { ratio, .. } => *ratio,
                        Node::Pane(_) => 0.5,
                    },
                    first: Box::new(left),
                    second: Box::new(right),
                }),
                (Some(left), None) => Some(left),
                (None, Some(right)) => Some(right),
                (None, None) => None,
            }
        }
    }
}

fn set_ratio(node: &mut Node, split: u64, ratio: f32) {
    match node {
        Node::Pane(_) => {}
        Node::Split {
            id,
            ratio: slot,
            first,
            second,
            ..
        } => {
            if *id == split {
                *slot = ratio;
            } else {
                set_ratio(first, split, ratio);
                set_ratio(second, split, ratio);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_copies_the_active_file_and_close_collapses_the_pane() {
        let mut layout = Layout::default();
        layout.open_in_focused(PathBuf::from("main.rg"));
        layout.open_in_focused(PathBuf::from("lib.rg"));
        let new_id = layout.split_focused(Axis::Right);
        assert_eq!(layout.panes().len(), 2);
        assert_eq!(
            layout.pane(new_id).and_then(|pane| pane.active.clone()),
            Some(PathBuf::from("lib.rg"))
        );
        layout.close_tab(new_id, Path::new("lib.rg"));
        assert_eq!(layout.panes().len(), 1);
        assert!(layout.contains_path(Path::new("main.rg")));
    }

    #[test]
    fn moving_the_last_tab_closes_the_source_pane() {
        let mut layout = Layout::default();
        layout.open_in_focused(PathBuf::from("a.rg"));
        let right = layout.split_focused(Axis::Right);
        layout.open_in_focused(PathBuf::from("b.rg"));
        let left = layout
            .panes()
            .iter()
            .find(|pane| pane.id != right)
            .unwrap()
            .id;
        layout.move_tab(right, Path::new("a.rg"), left);
        layout.move_tab(right, Path::new("b.rg"), left);
        assert_eq!(layout.panes().len(), 1);
        assert!(
            layout
                .pane(left)
                .unwrap()
                .tabs
                .iter()
                .any(|tab| tab.ends_with("b.rg"))
        );
    }

    #[test]
    fn layout_round_trips_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "rgide-layout-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut layout = Layout::default();
        layout.open_in_focused(PathBuf::from("main.rg"));
        layout.split_focused(Axis::Down);
        layout.save(&dir).unwrap();
        let loaded = Layout::load(&dir);
        assert_eq!(loaded.panes().len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_split_panes_close_when_another_pane_has_tabs() {
        let mut layout = Layout::default();
        layout.open_in_focused(PathBuf::from("main.rg"));
        let filled = layout.focused;
        let empty = layout.split_focused(Axis::Right);
        if let Some(pane) = layout.pane_mut(empty) {
            pane.tabs.clear();
            pane.active = None;
        }
        layout.focused = filled;
        layout.close_empty_panes();
        assert_eq!(layout.panes().len(), 1);
        assert!(layout.contains_path(Path::new("main.rg")));
        assert_eq!(layout.focused, filled);
    }

    #[test]
    fn saved_split_with_an_empty_side_loads_and_collapses() {
        let json = r#"{
          "root": {
            "kind": "split",
            "id": 3,
            "axis": "right",
            "ratio": 0.5,
            "first": {"kind": "pane", "id": 1, "tabs": [], "active": null, "preview": false},
            "second": {
              "kind": "pane",
              "id": 2,
              "tabs": ["main.rg"],
              "active": "main.rg",
              "preview": false
            }
          },
          "focused": 2,
          "next_id": 4
        }"#;
        let mut layout: Layout = serde_json::from_str(json).unwrap();
        layout.close_empty_panes();
        assert_eq!(layout.panes().len(), 1);
        assert_eq!(
            layout.focused_pane().active.clone(),
            Some(PathBuf::from("main.rg"))
        );
    }

    #[test]
    fn a_single_empty_pane_is_kept() {
        let mut layout = Layout::default();
        layout.close_empty_panes();
        assert_eq!(layout.panes().len(), 1);
        assert!(layout.focused_pane().tabs.is_empty());
    }
}
