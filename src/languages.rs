//! Editor language names for RoseGold, Markdown, HTML, and FFI companion files.

use std::path::Path;

/// Language name the editor highlighter and editing rules understand.
pub fn language_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rg" => "rosegold",
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "rs" => "rust",
        "lua" => "lua",
        _ => return None,
    })
}

/// Native grammar an extension language can use when `engine = "ffi"`.
pub fn ffi_language(id: &str, extensions: &[String]) -> Option<&'static str> {
    if let Some(name) = canonical_ffi_name(id) {
        return Some(name);
    }
    extensions
        .iter()
        .find_map(|ext| canonical_ffi_name(ext.trim_start_matches('.')))
}

fn canonical_ffi_name(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "c" | "h" => "c",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" => "cpp",
        "rust" | "rs" => "rust",
        "lua" => "lua",
        "markdown" | "md" => "markdown",
        "html" | "htm" => "html",
        _ => return None,
    })
}

pub fn is_preview_file(path: &Path) -> bool {
    matches!(language_for_path(path), Some("markdown") | Some("html"))
}

pub fn is_markdown_file(path: &Path) -> bool {
    language_for_path(path) == Some("markdown")
}

pub fn is_html_file(path: &Path) -> bool {
    language_for_path(path) == Some("html")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn maps_rosegold_preview_and_ffi_extensions() {
        assert_eq!(language_for_path(Path::new("main.rg")), Some("rosegold"));
        assert_eq!(language_for_path(Path::new("notes.MD")), Some("markdown"));
        assert_eq!(language_for_path(Path::new("page.html")), Some("html"));
        assert_eq!(language_for_path(Path::new("ffi.h")), Some("c"));
        assert_eq!(language_for_path(Path::new("add.cpp")), Some("cpp"));
        assert_eq!(language_for_path(Path::new("lib.rs")), Some("rust"));
        assert_eq!(language_for_path(Path::new("add.lua")), Some("lua"));
        assert_eq!(language_for_path(Path::new("readme.txt")), None);
    }

    #[test]
    fn ffi_engine_resolves_known_native_grammars() {
        assert_eq!(ffi_language("c", &[]), Some("c"));
        assert_eq!(ffi_language("native", &["hpp".into()]), Some("cpp"));
        assert_eq!(ffi_language("notes", &["note".into()]), None);
    }
}
