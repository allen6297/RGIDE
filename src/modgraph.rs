//! Project module graph from `import` declarations.

use crate::grammar;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleNode {
    pub id: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleEdge {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleGraph {
    pub nodes: Vec<ModuleNode>,
    pub edges: Vec<ModuleEdge>,
}

/// Scan `.rg` files under `root` and record which project modules import which.
pub fn project_graph(root: &Path) -> ModuleGraph {
    let mut files = Vec::new();
    collect_rg(root, &mut files);
    files.sort();
    let mut nodes = Vec::new();
    let mut by_id = BTreeMap::new();
    for path in &files {
        let id = module_id(root, path);
        by_id.insert(id.clone(), path.clone());
        nodes.push(ModuleNode {
            id,
            path: path.clone(),
        });
    }
    let mut edges = Vec::new();
    for path in &files {
        let from = module_id(root, path);
        let Ok(source) = fs::read_to_string(path) else {
            continue;
        };
        for import in imports(&source) {
            if let Some(to) = resolve_import(&import, &by_id) {
                if to != from
                    && !edges
                        .iter()
                        .any(|edge: &ModuleEdge| edge.from == from && edge.to == to)
                {
                    edges.push(ModuleEdge {
                        from: from.clone(),
                        to,
                    });
                }
            }
        }
    }
    ModuleGraph { nodes, edges }
}

/// Import paths written in `source`, such as `src.math.add` or `src::math::add`.
pub fn imports(source: &str) -> Vec<String> {
    let mut parser = Parser::new();
    if parser.set_language(&grammar::language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    collect_imports(tree.root_node(), source, &mut found);
    found
}

fn collect_imports(node: Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "import_declaration" {
        let text = node.utf8_text(source.as_bytes()).unwrap_or("");
        for path in import_paths(text) {
            if !out.iter().any(|item| item == &path) {
                out.push(path);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_imports(child, source, out);
    }
}

fn import_paths(text: &str) -> Vec<String> {
    let trimmed = text.trim().trim_end_matches(';').trim();
    let rest = trimmed.strip_prefix("import").unwrap_or(trimmed).trim();
    rest.split(',')
        .map(|part| part.trim().replace("::", "."))
        .filter(|part| !part.is_empty())
        .collect()
}

fn resolve_import(import: &str, modules: &BTreeMap<String, PathBuf>) -> Option<String> {
    if modules.contains_key(import) {
        return Some(import.to_string());
    }
    let dotted = import.replace("::", ".");
    if modules.contains_key(&dotted) {
        return Some(dotted);
    }
    None
}

pub fn module_id(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<String> = relative
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    if let Some(last) = parts.last_mut() {
        if last == "lib.rg" || last == "mod.rg" {
            parts.pop();
        } else if let Some(stem) = last.strip_suffix(".rg") {
            *last = stem.to_string();
        }
    }
    parts.join(".")
}

fn collect_rg(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if path.is_dir() {
            collect_rg(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rg") {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_main_imports_folder_modules() {
        let root = PathBuf::from("examples/sample");
        let graph = project_graph(&root);
        assert!(
            graph.nodes.iter().any(|node| node.id == "main"),
            "{:?}",
            graph.nodes
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == "main" && edge.to == "src.math.add"),
            "{:?}",
            graph.edges
        );
        let add = graph
            .nodes
            .iter()
            .find(|node| node.id == "src.math.add")
            .unwrap();
        assert!(add.path.ends_with("src/math/add/lib.rg"));
    }

    #[test]
    fn parses_dot_and_colon_imports() {
        let found = imports("import src.hello;\nimport src::math::add, src.util.greet;\n");
        assert!(found.iter().any(|item| item == "src.hello"), "{found:?}");
        assert!(found.iter().any(|item| item == "src.math.add"), "{found:?}");
        assert!(
            found.iter().any(|item| item == "src.util.greet"),
            "{found:?}"
        );
    }
}
