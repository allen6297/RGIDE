//! Detect RoseGold `mod name { ... }` blocks and assign background colors.
//!
//! File-level `mod name;` declarations are ignored.

use crate::grammar;
use crate::settings::Settings;
use std::collections::HashMap;
use std::path::Path;
use tree_sitter::{Node, Parser};

/// One brace-delimited module block in a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModBlock {
    pub name: String,
    /// Inclusive start row (0-based).
    pub start_row: usize,
    /// Inclusive end row (0-based).
    pub end_row: usize,
    /// Nesting depth; 0 is a top-level block.
    pub depth: usize,
}

/// Default palette used when the user has not picked a color.
pub const DEFAULT_PALETTE: &[&str] = &[
    "#e11d48", "#d97706", "#65a30d", "#0d9488", "#2563eb", "#7c3aed", "#db2777", "#0891b2",
];

/// Parse `source` and return every `mod name { ... }` block.
pub fn find_mod_blocks(source: &str) -> Vec<ModBlock> {
    let mut parser = Parser::new();
    if parser.set_language(&grammar::language()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    collect_blocks(tree.root_node(), source, 0, &mut blocks);
    blocks
}

fn collect_blocks(node: Node, source: &str, depth: usize, out: &mut Vec<ModBlock>) {
    let mut next_depth = depth;
    if node.kind() == "mod_declaration"
        && let Some(name_node) = node.child_by_field_name("name")
    {
        let name = name_node
            .utf8_text(source.as_bytes())
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            out.push(ModBlock {
                name,
                start_row: node.start_position().row,
                end_row: node.end_position().row,
                depth,
            });
            next_depth = depth + 1;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_blocks(child, source, next_depth, out);
    }
}

/// Unique module names in source order.
pub fn module_names(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for block in find_mod_blocks(source) {
        if !names.iter().any(|n| n == &block.name) {
            names.push(block.name);
        }
    }
    names
}

/// Module names from every `.rg` file under `root`, plus any extra sources.
/// Names are unique and sorted so Settings can list the whole project.
pub fn project_module_names(root: Option<&Path>, extra_sources: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(root) = root {
        collect_project_modules(root, &mut names);
    }
    for source in extra_sources {
        for name in module_names(source) {
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn collect_project_modules(dir: &Path, names: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if matches!(
                name.as_ref(),
                ".git" | "target" | "node_modules" | ".hg" | ".svn"
            ) {
                continue;
            }
            collect_project_modules(&path, names);
            continue;
        }
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rg"))
            && let Ok(source) = std::fs::read_to_string(&path)
        {
            for module in module_names(&source) {
                if !names.iter().any(|existing| existing == &module) {
                    names.push(module);
                }
            }
        }
    }
}

/// Hex color for a module name, using a saved override when present.
pub fn color_for_module(name: &str, settings: &Settings) -> String {
    if let Some(saved) = settings.module_colors.get(name)
        && parse_hex(saved).is_some()
    {
        return normalize_hex(saved);
    }
    default_color_for_module(name).to_string()
}

/// Assign colors for the module names in one file.
///
/// Saved overrides win. Remaining names keep their hash color when it is free,
/// otherwise they take the next unused palette entry so neighboring blocks stay
/// distinct.
pub fn assigned_colors(names: &[String], settings: &Settings) -> HashMap<String, String> {
    let mut assigned = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for name in names {
        if let Some(saved) = settings.module_colors.get(name)
            && parse_hex(saved).is_some()
        {
            let hex = normalize_hex(saved);
            used.insert(hex.clone());
            assigned.insert(name.clone(), hex);
        }
    }
    for name in names {
        if assigned.contains_key(name) {
            continue;
        }
        let start = palette_index(name);
        let mut chosen = DEFAULT_PALETTE[start].to_string();
        for offset in 0..DEFAULT_PALETTE.len() {
            let candidate = DEFAULT_PALETTE[(start + offset) % DEFAULT_PALETTE.len()];
            if !used.contains(candidate) {
                chosen = candidate.to_string();
                break;
            }
        }
        used.insert(chosen.clone());
        assigned.insert(name.clone(), chosen);
    }
    assigned
}

fn palette_index(name: &str) -> usize {
    let mut hash: u32 = 2166136261;
    for b in name.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(16777619);
    }
    (hash as usize) % DEFAULT_PALETTE.len()
}

pub fn default_color_for_module(name: &str) -> &'static str {
    DEFAULT_PALETTE[palette_index(name)]
}

/// Map each buffer row to the innermost module color that covers it.
pub fn row_colors(source: &str, settings: &Settings) -> HashMap<usize, String> {
    let names = module_names(source);
    let colors = assigned_colors(&names, settings);
    let mut blocks = find_mod_blocks(source);
    blocks.sort_by_key(|b| b.depth);
    let mut rows = HashMap::new();
    for block in blocks {
        let color = colors
            .get(&block.name)
            .cloned()
            .unwrap_or_else(|| color_for_module(&block.name, settings));
        for row in block.start_row..=block.end_row {
            rows.insert(row, color.clone());
        }
    }
    rows
}

pub fn parse_hex(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

pub fn normalize_hex(value: &str) -> String {
    match parse_hex(value) {
        Some((r, g, b)) => format!("#{r:02x}{g:02x}{b:02x}"),
        None => value.to_string(),
    }
}

pub fn rgb_u32(value: &str) -> Option<u32> {
    let (r, g, b) = parse_hex(value)?;
    Some((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn finds_brace_blocks_and_skips_file_mod_declarations() {
        let source = "\
mod main;

mod util {
    fn greet() {}
}

mod math {
    fn add() {}
    mod inner {
        fn nested() {}
    }
}

mod util {
    fn again() {}
}
";
        let blocks = find_mod_blocks(source);
        let names: Vec<_> = blocks.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["util", "math", "inner", "util"]);
        assert!(
            blocks
                .iter()
                .all(|b| b.start_row < b.end_row || b.start_row == b.end_row)
        );
        assert!(!blocks.iter().any(|b| b.name == "main"));
        let inner = blocks.iter().find(|b| b.name == "inner").unwrap();
        assert_eq!(inner.depth, 1);
        assert_eq!(module_names(source), vec!["util", "math", "inner"]);
    }

    #[test]
    fn same_name_shares_a_default_color() {
        assert_eq!(
            default_color_for_module("util"),
            default_color_for_module("util")
        );
        let source = "mod util {\n}\nmod util {\n}\n";
        let settings = Settings::default();
        let rows = row_colors(source, &settings);
        assert_eq!(rows.get(&0), rows.get(&3));
    }

    #[test]
    fn custom_color_overrides_the_default() {
        let mut settings = Settings::default();
        settings
            .module_colors
            .insert("util".into(), "#112233".into());
        assert_eq!(color_for_module("util", &settings), "#112233");
        assert_eq!(
            color_for_module("math", &settings),
            default_color_for_module("math")
        );
    }

    #[test]
    fn inner_block_overrides_outer_row_color() {
        let source = "mod outer {\n    mod inner {\n    }\n}\n";
        let mut settings = Settings::default();
        settings
            .module_colors
            .insert("outer".into(), "#111111".into());
        settings
            .module_colors
            .insert("inner".into(), "#222222".into());
        let rows = row_colors(source, &settings);
        assert_eq!(rows.get(&0).map(String::as_str), Some("#111111"));
        assert_eq!(rows.get(&1).map(String::as_str), Some("#222222"));
        assert_eq!(rows.get(&3).map(String::as_str), Some("#111111"));
    }

    #[test]
    fn distinct_names_in_one_file_get_distinct_default_colors() {
        let names = vec!["math".into(), "inner".into(), "util".into()];
        let colors = assigned_colors(&names, &Settings::default());
        assert_ne!(colors.get("math"), colors.get("inner"));
        assert_ne!(colors.get("math"), colors.get("util"));
        assert_ne!(colors.get("inner"), colors.get("util"));
        let again = assigned_colors(&names, &Settings::default());
        assert_eq!(colors, again);
    }

    #[test]
    fn project_scan_finds_mods_in_nested_files() {
        let root = Path::new("examples/sample");
        let names = project_module_names(Some(root), &[]);
        assert!(names.iter().any(|name| name == "math"), "{names:?}");
        assert!(names.iter().any(|name| name == "inner"), "{names:?}");
        assert!(names.iter().any(|name| name == "util"), "{names:?}");
        let empty = project_module_names(Some(Path::new("examples/hello")), &[]);
        assert!(empty.is_empty(), "{empty:?}");
    }

    #[test]
    fn parse_hex_accepts_hash_and_plain() {
        assert_eq!(parse_hex("#AaBbCc"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex("112233"), Some((0x11, 0x22, 0x33)));
        assert_eq!(parse_hex("nope"), None);
    }
}
