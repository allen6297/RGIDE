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

/// Node placement for the visual module graph. Coordinates are in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedNode {
    pub id: String,
    pub path: PathBuf,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedEdge {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

pub const GRAPH_NODE_WIDTH: f32 = 148.0;
pub const GRAPH_NODE_HEIGHT: f32 = 34.0;

/// Place modules in columns. Importers sit left of the modules they import.
pub fn layout_graph(graph: &ModuleGraph) -> (Vec<PlacedNode>, Vec<PlacedEdge>) {
    let mut column: BTreeMap<String, usize> = graph
        .nodes
        .iter()
        .map(|node| (node.id.clone(), 0usize))
        .collect();
    for _ in 0..graph.nodes.len().max(1) {
        let mut changed = false;
        for edge in &graph.edges {
            let from = column.get(&edge.from).copied().unwrap_or(0);
            let next = from + 1;
            if column.get(&edge.to).copied().unwrap_or(0) < next {
                column.insert(edge.to.clone(), next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut rows: BTreeMap<usize, usize> = BTreeMap::new();
    let mut placed = Vec::new();
    let mut centers = BTreeMap::new();
    for node in &graph.nodes {
        let col = column.get(&node.id).copied().unwrap_or(0);
        let row = rows.entry(col).or_insert(0);
        let x = 24.0 + col as f32 * (GRAPH_NODE_WIDTH + 72.0);
        let y = 24.0 + *row as f32 * (GRAPH_NODE_HEIGHT + 22.0);
        *row += 1;
        centers.insert(
            node.id.clone(),
            (x + GRAPH_NODE_WIDTH, y + GRAPH_NODE_HEIGHT / 2.0, x, y),
        );
        placed.push(PlacedNode {
            id: node.id.clone(),
            path: node.path.clone(),
            x,
            y,
        });
    }
    let mut edges = Vec::new();
    for edge in &graph.edges {
        let Some(from) = centers.get(&edge.from) else {
            continue;
        };
        let Some(to) = centers.get(&edge.to) else {
            continue;
        };
        edges.push(PlacedEdge {
            x1: from.0,
            y1: from.1,
            x2: to.2,
            y2: to.3 + GRAPH_NODE_HEIGHT / 2.0,
        });
    }
    (placed, edges)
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

    #[test]
    fn layout_puts_imported_modules_to_the_right() {
        let graph = project_graph(Path::new("examples/sample"));
        let (nodes, edges) = layout_graph(&graph);
        let main = nodes.iter().find(|node| node.id == "main").unwrap();
        let add = nodes.iter().find(|node| node.id == "src.math.add").unwrap();
        assert!(add.x > main.x, "main at {}, add at {}", main.x, add.x);
        assert!(edges.iter().any(|edge| edge.x2 > edge.x1));
    }
}
