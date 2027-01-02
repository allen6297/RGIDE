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

    fn assert_clean(source: &str) {
        let tree = parse(source);
        assert!(
            !tree.root_node().has_error(),
            "expected a clean parse, got {}",
            tree.root_node().to_sexp()
        );
    }

    #[test]
    fn grammar_parses_view_builder_blocks() {
        assert_clean("fn main() {\n    view.vstack(8) {\n        view.text(\"hi\");\n    };\n}\n");
    }

    #[test]
    fn grammar_parses_trailing_closures() {
        assert_clean(
            "fn main() {\n    view.button(\"Add\") fn () {\n        print(1);\n    };\n}\n",
        );
    }

    #[test]
    fn grammar_parses_state_field_defaults() {
        assert_clean("struct Counter {\n    @State count: Int = 0;\n}\n");
    }

    #[test]
    fn grammar_parses_dollar_names() {
        assert_clean("fn main() {\n    print($name);\n}\n");
    }
}
