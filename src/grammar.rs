//! Vendored RoseGold tree-sitter grammar.

use tree_sitter::Language;

unsafe extern "C" {
    fn tree_sitter_rosegold() -> *const std::ffi::c_void;
}

/// Compiled RoseGold grammar (`tree-sitter-rosegold`).
pub fn language() -> Language {
    unsafe { Language::from_raw(tree_sitter_rosegold() as *const _) }
}

pub const HIGHLIGHTS_QUERY: &str = include_str!("../assets/highlights.scm");
pub const LANGUAGE_NAME: &str = "rosegold";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> tree_sitter::Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&language())
            .expect("RoseGold grammar should load");
        parser.parse(source, None).expect("parse")
    }

    #[test]
    fn grammar_parses_a_function() {
        let tree = parse("fn main(): Int {\n    return 0;\n}\n");
        assert!(!tree.root_node().has_error());
        assert_eq!(tree.root_node().kind(), "source_file");
    }

    #[test]
    fn grammar_parses_path_imports_and_file_mods() {
        let tree = parse("import std::ui, math;\nfrom vec import Vec2;\nmod buffer;\n");
        assert!(
            !tree.root_node().has_error(),
            "updated grammar should accept :: paths, comma imports, and mod name;"
        );
    }
}
