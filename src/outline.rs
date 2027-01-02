//! Outline of modules and functions in one RoseGold file.

use crate::grammar;
use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineKind {
    Module,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub kind: OutlineKind,
    pub name: String,
    /// Zero-based line of the definition.
    pub line: usize,
    /// Nesting depth. Top-level items are 0.
    pub depth: usize,
}

/// Modules and functions in source order.
pub fn outline(source: &str) -> Vec<OutlineItem> {
    let mut parser = Parser::new();
    if parser.set_language(&grammar::language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    collect(tree.root_node(), source, 0, &mut items);
    items
}

fn collect(node: Node, source: &str, depth: usize, out: &mut Vec<OutlineItem>) {
    let mut next = depth;
    if node.kind() == "mod_declaration" {
        if let Some(name) = node_name(node, source) {
            out.push(OutlineItem {
                kind: OutlineKind::Module,
                name,
                line: node.start_position().row,
                depth,
            });
            next = depth + 1;
        }
    } else if node.kind() == "function_declaration"
        || node.kind() == "function_item"
        || node.kind() == "method_declaration"
    {
        if let Some(name) = node_name(node, source) {
            out.push(OutlineItem {
                kind: OutlineKind::Function,
                name,
                line: node.start_position().row,
                depth,
            });
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect(child, source, next, out);
    }
}

fn node_name(node: Node, source: &str) -> Option<String> {
    let name = node.child_by_field_name("name")?;
    let text = name.utf8_text(source.as_bytes()).ok()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_modules_and_functions_with_nesting() {
        let source = "mod math {\n    fn add(a: Int, b: Int): Int {\n        return a + b;\n    }\n}\nfn main(): Int {\n    return 0;\n}\n";
        let items = outline(source);
        assert_eq!(items[0].name, "math");
        assert_eq!(items[0].kind, OutlineKind::Module);
        assert_eq!(items[0].line, 0);
        assert_eq!(items[1].name, "add");
        assert_eq!(items[1].depth, 1);
        assert_eq!(items[1].line, 1);
        assert_eq!(items[2].name, "main");
        assert_eq!(items[2].depth, 0);
        assert_eq!(items[2].line, 5);
    }

    #[test]
    fn sample_mods_file_has_colored_modules() {
        let source = std::fs::read_to_string("examples/sample/mods.rg").unwrap();
        let items = outline(&source);
        assert!(items.iter().any(|item| item.kind == OutlineKind::Module));
        assert!(items.iter().any(|item| item.kind == OutlineKind::Function));
    }

    #[test]
    fn view_methods_stay_in_the_outline() {
        let source = "struct CounterView {\n    @State count: Int = 0;\n    fn body(self): Node {\n        return view.vstack(8) {\n            view.button(\"Add\") fn () {\n                count = count + 1;\n            };\n        };\n    }\n}\nfn main() {\n    print($name);\n}\n";
        let items = outline(source);
        assert!(
            items.iter().any(|item| item.name == "body"),
            "outline should list methods in view structs, got {items:?}"
        );
        assert!(items.iter().any(|item| item.name == "main"), "{items:?}");
    }

    #[test]
    fn nested_module_stays_under_its_parent() {
        let source = std::fs::read_to_string("examples/sample/mods.rg").unwrap();
        let items = outline(&source);
        let inner = items.iter().find(|item| item.name == "inner").unwrap();
        let twice = items.iter().find(|item| item.name == "twice").unwrap();
        assert_eq!(inner.depth, 1, "{items:?}");
        assert_eq!(twice.depth, 2, "{items:?}");
    }
}
