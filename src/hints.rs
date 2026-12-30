//! Inlay hints from `rosegold lsp`, with a syntax-tree fallback.

use crate::grammar;
use crate::pos::position_to_offset;
use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position};
use serde_json::Value;

/// Parse an LSP `textDocument/inlayHint` result into editor hints.
pub fn parse_lsp_hints(result: &Value) -> Vec<InlayHint> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    items.iter().filter_map(parse_one).collect()
}

fn parse_one(item: &Value) -> Option<InlayHint> {
    let line = item.get("position")?.get("line")?.as_u64()? as u32;
    let character = item.get("position")?.get("character")?.as_u64()? as u32;
    let label = match item.get("label")? {
        Value::String(text) => InlayHintLabel::String(text.clone()),
        other => InlayHintLabel::String(other.to_string()),
    };
    let kind = match item.get("kind").and_then(Value::as_u64) {
        Some(1) => Some(InlayHintKind::TYPE),
        Some(2) => Some(InlayHintKind::PARAMETER),
        _ => None,
    };
    Some(InlayHint {
        position: Position { line, character },
        label,
        kind,
        text_edits: None,
        tooltip: None,
        padding_left: Some(true),
        padding_right: Some(true),
        data: None,
    })
}

/// Byte offset of a hint in `text`. Hints never change the buffer.
pub fn hint_offset(text: &str, hint: &InlayHint) -> usize {
    position_to_offset(text, hint.position.line, hint.position.character)
}

/// Fallback hints from the RoseGold syntax tree when the language server
/// does not answer. Parameter names come from functions declared in the same
/// file. Types are shown only when the declaration already writes one.
pub fn syntax_hints(text: &str) -> Vec<InlayHint> {
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar::language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut functions = std::collections::HashMap::new();
    collect_functions(tree.root_node(), text, &mut functions);
    let mut hints = Vec::new();
    collect_hints(tree.root_node(), text, &functions, &mut hints);
    hints
}

fn collect_functions(
    node: tree_sitter::Node,
    text: &str,
    functions: &mut std::collections::HashMap<String, Vec<String>>,
) {
    if node.kind() == "function_declaration" || node.kind() == "function_item" {
        if let Some(name) = node.child_by_field_name("name") {
            let params = parameter_names(node, text);
            functions.insert(text[name.byte_range()].to_string(), params);
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_functions(child, text, functions);
    }
}

fn parameter_names(function: tree_sitter::Node, text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor = function.walk();
    for child in function.children(&mut cursor) {
        if child.kind() == "parameters" || child.kind() == "parameter_list" {
            let mut inner = child.walk();
            for param in child.children(&mut inner) {
                if param.kind().contains("parameter") {
                    if let Some(name) = param.child_by_field_name("name").or_else(|| {
                        let mut walk = param.walk();
                        param
                            .children(&mut walk)
                            .find(|node| node.kind() == "identifier")
                    }) {
                        names.push(text[name.byte_range()].to_string());
                    }
                }
            }
        }
    }
    names
}

fn collect_hints(
    node: tree_sitter::Node,
    text: &str,
    functions: &std::collections::HashMap<String, Vec<String>>,
    hints: &mut Vec<InlayHint>,
) {
    if node.kind() == "postfix_expression" || node.kind() == "call_expression" {
        if let Some(callee) = call_name(node, text) {
            if let Some(params) = functions.get(&callee) {
                let args = call_arguments(node);
                for (arg, name) in args.into_iter().zip(params.iter()) {
                    let start = arg.start_byte();
                    let pos = crate::pos::offset_to_position(text, start);
                    hints.push(InlayHint {
                        position: Position {
                            line: pos.line,
                            character: pos.character,
                        },
                        label: InlayHintLabel::String(format!("{name}:")),
                        kind: Some(InlayHintKind::PARAMETER),
                        text_edits: None,
                        tooltip: None,
                        padding_left: Some(true),
                        padding_right: Some(true),
                        data: None,
                    });
                }
            }
        }
    }
    if node.kind() == "var_declaration" || node.kind() == "let_declaration" {
        if let Some(name) = node.child_by_field_name("name") {
            if let Some(ty) = declared_type(node) {
                let end = name.end_byte();
                let pos = crate::pos::offset_to_position(text, end);
                let label = text[ty.byte_range()].trim();
                if !label.is_empty() {
                    hints.push(InlayHint {
                        position: Position {
                            line: pos.line,
                            character: pos.character,
                        },
                        label: InlayHintLabel::String(format!(": {label}")),
                        kind: Some(InlayHintKind::TYPE),
                        text_edits: None,
                        tooltip: None,
                        padding_left: Some(false),
                        padding_right: Some(true),
                        data: None,
                    });
                }
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_hints(child, text, functions, hints);
    }
}

fn declared_type(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    if let Some(ty) = node.child_by_field_name("type") {
        return Some(ty);
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == "type" || child.kind().ends_with("_type"))
}

fn call_name(node: tree_sitter::Node, text: &str) -> Option<String> {
    let mut cursor = node.walk();
    let has_call = node
        .children(&mut cursor)
        .any(|child| child.kind() == "call_suffix" || child.kind() == "generic_call_suffix");
    if !has_call && node.kind() != "call_expression" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .or_else(|| node.child(0))?;
    let raw = text[function.byte_range()].trim();
    raw.rsplit(['.', ':']).next().map(|name| {
        name.trim_end_matches(|ch: char| !ch.is_alphanumeric() && ch != '_')
            .to_string()
    })
}

fn call_arguments(node: tree_sitter::Node) -> Vec<tree_sitter::Node> {
    let mut args = Vec::new();
    collect_arguments(node, &mut args);
    args
}

fn collect_arguments<'a>(node: tree_sitter::Node<'a>, args: &mut Vec<tree_sitter::Node<'a>>) {
    if node.kind() == "arguments" || node.kind() == "argument_list" {
        let mut inner = node.walk();
        for arg in node.children(&mut inner) {
            if arg.is_named() {
                args.push(arg);
            }
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "arguments"
            || child.kind() == "call_suffix"
            || child.kind() == "generic_call_suffix"
            || child.kind() == "argument_list"
        {
            collect_arguments(child, args);
        }
    }
}

/// Lines whose `fn main` definition should show a run button. Zero-based.
pub fn main_lines(text: &str) -> Vec<usize> {
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar::language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    find_main(tree.root_node(), text, &mut lines);
    lines
}

fn find_main(node: tree_sitter::Node, text: &str, lines: &mut Vec<usize>) {
    if node.kind() == "function_declaration" || node.kind() == "function_item" {
        if let Some(name) = node.child_by_field_name("name") {
            if &text[name.byte_range()] == "main" {
                lines.push(node.start_position().row);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        find_main(child, text, lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_hints_keep_parameter_and_type_labels() {
        let result = serde_json::json!([
            {"position": {"line": 3, "character": 12}, "label": ": String", "kind": 1},
            {"position": {"line": 4, "character": 14}, "label": "a:", "kind": 2}
        ]);
        let hints = parse_lsp_hints(&result);
        assert_eq!(hints.len(), 2);
        assert_eq!(hints[0].kind, Some(InlayHintKind::TYPE));
        assert_eq!(hints[1].kind, Some(InlayHintKind::PARAMETER));
        let text = "mod main;\nfn main(): Int {\n    return 0;\n}\nvar name = \"hi\";\nprint(add(1, 2));\n";
        let before = text.to_string();
        let _ = hint_offset(text, &hints[0]);
        assert_eq!(text, before);
    }

    #[test]
    fn syntax_fallback_names_local_call_arguments() {
        let text = "fn add(a: Int, b: Int): Int {\n    return a + b;\n}\nfn main(): Int {\n    return add(1, 2);\n}\n";
        let hints = syntax_hints(text);
        let labels: Vec<String> = hints
            .iter()
            .map(|hint| match &hint.label {
                InlayHintLabel::String(label) => label.clone(),
                _ => String::new(),
            })
            .collect();
        assert!(
            labels.iter().any(|label| label == "a:") && labels.iter().any(|label| label == "b:"),
            "expected parameter hints, got {labels:?}"
        );
        assert_eq!(main_lines(text), vec![3]);
    }
}
