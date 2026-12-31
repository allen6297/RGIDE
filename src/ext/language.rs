//! Register extension languages and map file extensions to them.

use crate::grammar;
use rgide_ext_api::{HighlightEngine, Language};
use std::path::Path;
use tree_sitter::Language as TsLanguage;

unsafe extern "C" {
    fn tree_sitter_rgide_rules() -> *const std::ffi::c_void;
}

pub fn rules_language() -> TsLanguage {
    unsafe { TsLanguage::from_raw(tree_sitter_rgide_rules() as *const _) }
}

/// Highlight query for one rules-based language.
pub fn highlights_query(language: &Language) -> String {
    let mut query = String::from("(comment) @comment\n(string) @string\n(number) @number\n");
    let keywords: Vec<String> = language
        .keywords
        .iter()
        .filter(|word| !word.is_empty())
        .map(|word| regex_escape(word))
        .collect();
    if !keywords.is_empty() {
        query.push_str(&format!(
            "((identifier) @keyword\n (#match? @keyword \"^({})$\"))\n",
            keywords.join("|")
        ));
    }
    let _ = &language.line_comment;
    let _ = &language.block_comment;
    query
}

fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if matches!(
            ch,
            '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn language_for_path(path: &Path, languages: &[Language]) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    languages.iter().find_map(|language| {
        language
            .extensions
            .iter()
            .any(|item| item.eq_ignore_ascii_case(ext))
            .then(|| language.id.clone())
    })
}

/// Register languages with the editor highlighter. FFI languages stay plain until that engine exists.
pub fn register_languages(languages: &[Language]) {
    let registry = gpui_component::highlighter::LanguageRegistry::singleton();
    for language in languages {
        let config = match language.engine {
            HighlightEngine::Rules => gpui_component::highlighter::LanguageConfig::new(
                language.id.clone(),
                rules_language(),
                vec![],
                &highlights_query(language),
                "",
                "",
            ),
            HighlightEngine::Ffi => {
                gpui_component::highlighter::LanguageConfig::plain(language.id.clone())
            }
        };
        registry.register(&language.id, &config);
    }
    let _ = grammar::LANGUAGE_NAME;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_files_map_to_the_registered_language() {
        let language = Language {
            id: "notes".into(),
            name: "Notes".into(),
            extensions: vec!["note".into()],
            keywords: vec!["todo".into(), "done".into()],
            line_comment: Some("#".into()),
            block_comment: None,
            engine: HighlightEngine::Rules,
        };
        assert_eq!(
            language_for_path(Path::new("inbox.NOTE"), &[language.clone()]).as_deref(),
            Some("notes")
        );
        let query = highlights_query(&language);
        assert!(query.contains("todo|done"), "{query}");
        assert!(query.contains("@comment"));
    }

    #[test]
    fn rules_grammar_parses_a_note() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&rules_language())
            .expect("rules grammar");
        let tree = parser
            .parse("# comment\ntodo \"ship\" 2\n", None)
            .expect("parse");
        assert!(
            !tree.root_node().has_error(),
            "{}",
            tree.root_node().to_sexp()
        );
    }
}
