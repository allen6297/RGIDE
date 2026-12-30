//! Folder scan for the file tree.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsNode {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub children: Vec<FsNode>,
}

const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".hg", ".svn"];

/// Recursively list a folder. Directories come first, then files, both A–Z.
pub fn scan_folder(root: &Path) -> FsNode {
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(".")
        .to_string();
    FsNode {
        path: root.to_path_buf(),
        name,
        is_dir: true,
        children: scan_children(root),
    }
}

fn scan_children(dir: &Path) -> Vec<FsNode> {
    let mut nodes = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return nodes;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name != ".rg" {
            continue;
        }
        let is_dir = path.is_dir();
        if is_dir && SKIP_DIRS.iter().any(|skip| name == *skip) {
            continue;
        }
        let children = if is_dir {
            scan_children(&path)
        } else {
            Vec::new()
        };
        nodes.push(FsNode {
            path,
            name,
            is_dir,
            children,
        });
    }
    nodes.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    nodes
}

pub fn is_rosegold_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("rg"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn scans_and_skips_git_and_target() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-tree-{nanos}"));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(
            root.join("src").join("main.rg"),
            "fn main(): Int { return 0; }\n",
        )
        .unwrap();
        fs::write(root.join("README.md"), "hi").unwrap();

        let tree = scan_folder(&root);
        let names: Vec<_> = tree.children.iter().map(|n| n.name.as_str()).collect();
        assert!(names.contains(&"src"));
        assert!(names.contains(&"README.md"));
        assert!(!names.contains(&".git"));
        assert!(!names.contains(&"target"));
        let src = tree.children.iter().find(|n| n.name == "src").unwrap();
        assert_eq!(src.children[0].name, "main.rg");
        assert!(is_rosegold_file(&src.children[0].path));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scans_nested_folders() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-nested-{nanos}"));
        fs::create_dir_all(root.join("src").join("util")).unwrap();
        fs::write(
            root.join("src").join("util").join("greet.rg"),
            "mod greet;\n",
        )
        .unwrap();
        fs::write(root.join("main.rg"), "mod main;\n").unwrap();

        let tree = scan_folder(&root);
        let src = tree.children.iter().find(|n| n.name == "src").unwrap();
        assert!(src.is_dir);
        let util = src.children.iter().find(|n| n.name == "util").unwrap();
        assert!(util.is_dir);
        assert_eq!(util.children[0].name, "greet.rg");
        let _ = fs::remove_dir_all(root);
    }
}
