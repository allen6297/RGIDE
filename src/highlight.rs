//! Register the RoseGold grammar with gpui-component.

use crate::grammar::{self, HIGHLIGHTS_QUERY, LANGUAGE_NAME};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};

pub fn register_rosegold() {
    let config = LanguageConfig::new(
        LANGUAGE_NAME,
        grammar::language(),
        vec![],
        HIGHLIGHTS_QUERY,
        "",
        "",
    );
    let registry = LanguageRegistry::singleton();
    registry.register(LANGUAGE_NAME, &config);
    // Markdown fences use ```rg. Register the same grammar under that name.
    let alias = LanguageConfig::new("rg", grammar::language(), vec![], HIGHLIGHTS_QUERY, "", "");
    registry.register("rg", &alias);
}
