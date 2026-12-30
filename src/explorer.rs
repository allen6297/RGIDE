//! File-tree expansion that survives explorer refreshes.

use std::collections::HashSet;

/// Remembers folders the user collapsed. New folders start expanded.
#[derive(Debug, Default, Clone)]
pub struct FolderExpansion {
    collapsed: HashSet<String>,
}

impl FolderExpansion {
    pub fn is_expanded(&self, id: &str) -> bool {
        !self.collapsed.contains(id)
    }

    pub fn set_expanded(&mut self, id: impl Into<String>, expanded: bool) {
        let id = id.into();
        if expanded {
            self.collapsed.remove(&id);
        } else {
            self.collapsed.insert(id);
        }
    }

    pub fn clear(&mut self) {
        self.collapsed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsed_folders_stay_collapsed_after_refresh() {
        let mut expansion = FolderExpansion::default();
        assert!(expansion.is_expanded("/proj/src"));
        expansion.set_expanded("/proj/src", false);
        expansion.set_expanded("/proj/src/math", false);

        // A git poll rebuilds the tree from disk; expansion must come from this map.
        assert!(!expansion.is_expanded("/proj/src"));
        assert!(!expansion.is_expanded("/proj/src/math"));
        assert!(expansion.is_expanded("/proj/src/util"));

        expansion.set_expanded("/proj/src", true);
        assert!(expansion.is_expanded("/proj/src"));
        assert!(!expansion.is_expanded("/proj/src/math"));
    }

    #[test]
    fn opening_another_folder_resets_expansion() {
        let mut expansion = FolderExpansion::default();
        expansion.set_expanded("/old/src", false);
        expansion.clear();
        assert!(expansion.is_expanded("/old/src"));
    }
}
